//! Which links a Windows process with administrator rights follows in a path that the user has selected.
//!
//! Such a process can write everywhere, and another account must not decide where it does that. It
//! follows a link that no other account can change. Folders at the top of a drive usually let every
//! account change what is created in them, links included. Such a link is followed if each account
//! that can change it can also change the directory to which it leads: it gains nothing by leading
//! somebody there.

use crate::config::WindowsObjectSecurity;

const EVERYONE: &str = "S-1-1-0";
const AUTHENTICATED_USERS: &str = "S-1-5-11";
const OWNER_RIGHTS: &str = "S-1-3-4";
const TRUSTED_INSTALLER: &str = "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";

// Write data or attributes, delete, change the ACL, take ownership, and generic write and all.
const CHANGE_LINK: u32 = 0x5000_0000 | 0x000d_0000 | 0x0000_0102;
// Add files and directories, and delete.
const CHANGE_DIRECTORY: u32 = 0x0001_0006;
const DELETE: u32 = 0x0001_0000;
const DELETE_CHILD: u32 = 0x40;
const GENERIC_ALL: u32 = 0x1000_0000;

/// Whether this account can change everything anyway, or is the trusted `user`.
pub(super) fn is_trusted(account: &str, user: Option<&str>) -> bool {
    [WindowsObjectSecurity::SYSTEM, WindowsObjectSecurity::ADMINISTRATORS, TRUSTED_INSTALLER]
        .iter().copied().chain(user).any(|trusted| trusted.eq_ignore_ascii_case(account))
}

/// The other accounts that can change this link. An entry of a kind that is not known has no name.
pub(super) fn who_can_change(link: &WindowsObjectSecurity, user: Option<&str>) -> Vec<String> {
    let granted = link.aces.iter()
        .filter(|ace| ace.allow && ace.flags & WindowsObjectSecurity::INHERIT_ONLY == 0 && ace.mask & CHANGE_LINK != 0)
        .map(|ace| &ace.sid)
        .filter(|account| *account != OWNER_RIGHTS);
    // The owner can always change the ACL.
    std::iter::once(&link.owner).chain(granted).filter(|account| !is_trusted(account, user)).cloned().collect()
}

/// Whether each of these accounts can create and remove files in this directory.
pub(super) fn all_can_change(directory: &WindowsObjectSecurity, accounts: &[String]) -> bool {
    accounts.iter().all(|account| has_rights(directory, account, CHANGE_DIRECTORY))
}

/// Whether each of these accounts can remove this file or directory itself. There are two ways to be allowed that.
pub(super) fn all_can_remove(directory: &WindowsObjectSecurity, object: &WindowsObjectSecurity, accounts: &[String]) -> bool {
    accounts.iter().all(|account| has_rights(object, account, DELETE) || has_rights(directory, account, DELETE_CHILD))
}

fn has_rights(object: &WindowsObjectSecurity, account: &str, rights: u32) -> bool {
    // The built-in guest is no authenticated user.
    let authenticated = account == AUTHENTICATED_USERS
        || account.starts_with("S-1-5-21-") && !account.ends_with("-501");
    // Windows itself puts everybody who has signed in into the group of the users.
    let groups = [AUTHENTICATED_USERS, WindowsObjectSecurity::USERS];
    let concerns = |sid: &str| !sid.is_empty()
        && (sid == account || sid == EVERYONE || authenticated && groups.contains(&sid));
    let (mut granted, mut denied) = (0, 0);
    for ace in object.aces.iter().filter(|ace| ace.flags & WindowsObjectSecurity::INHERIT_ONLY == 0) {
        // The account can be a member of any group that is denied something.
        if !ace.allow { denied |= ace.mask; }
        else if concerns(&ace.sid) { granted |= if ace.mask & GENERIC_ALL != 0 { u32::MAX } else { ace.mask }; }
    }
    granted & !denied & rights == rights
}

/// Where a junction, a mounted volume or a symbolic link leads, from its reparse data. The path is
/// absolute, or relative to the directory of the link.
pub(super) fn target(data: &[u8]) -> Option<Vec<u16>> {
    const MOUNT_POINT: u32 = 0xa000_0003;
    const SYMBOLIC_LINK: u32 = 0xa000_000c;
    let short = |at: usize| Some(u16::from_le_bytes([*data.get(at)?, *data.get(at + 1)?]));
    let long = |at: usize| Some(u32::from(short(at)?) | u32::from(short(at + 2)?) << 16);
    let (names, relative) = match long(0)? {
        MOUNT_POINT => (16, false),
        SYMBOLIC_LINK => (20, long(16)? & 1 != 0),
        _ => return None,
    };
    let start = names + usize::from(short(8)?);
    let name: Vec<u16> = data.get(start..start + usize::from(short(10)?))?
        .chunks_exact(2).map(|unit| u16::from_le_bytes([unit[0], unit[1]])).collect();
    if name.is_empty() || name.contains(&0) { return None; }
    if relative { return Some(name); }
    let wide = |text: &str| text.encode_utf16().collect::<Vec<_>>();
    // The system's own form of a path. `\\?\` is the one for programs.
    let path = name.strip_prefix(&wide(r"\??\")[..])?;
    let is_drive = path.get(1) == Some(&u16::from(b':'));
    let prefix = if is_drive { "" } else { r"\\?\" };
    Some([wide(prefix), path.to_vec()].concat())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::WindowsAce;

    const USER: &str = "S-1-5-21-1-2-3-1001";
    const OTHER: &str = "S-1-5-21-1-2-3-1002";
    const MODIFY: u32 = 0x0013_01bf;
    const READ: u32 = 0x0012_00a9;

    fn object(owner: &str, entries: &[(&str, u32)]) -> WindowsObjectSecurity {
        let entry = |sid: &str, mask| WindowsAce { allow: true, flags: 0, mask, sid: sid.to_owned() };
        let mut aces = vec![entry(WindowsObjectSecurity::SYSTEM, WindowsObjectSecurity::FULL),
            entry(WindowsObjectSecurity::ADMINISTRATORS, WindowsObjectSecurity::FULL)];
        aces.extend(entries.iter().map(|(sid, mask)| entry(sid, *mask)));
        WindowsObjectSecurity { owner: owner.to_owned(), protected: false, aces }
    }

    fn follows(link: &WindowsObjectSecurity, directory: &WindowsObjectSecurity) -> bool {
        all_can_change(directory, &who_can_change(link, Some(USER)))
    }

    #[test]
    fn a_link_leads_only_where_those_who_can_change_it_could_write_anyway() {
        const ADMIN: &str = WindowsObjectSecurity::ADMINISTRATORS;
        let system = object(TRUSTED_INSTALLER, &[(WindowsObjectSecurity::USERS, READ)]);
        let shared = object(ADMIN, &[(AUTHENTICATED_USERS, MODIFY)]);
        // Nobody else can change these links.
        for link in [object(ADMIN, &[(WindowsObjectSecurity::USERS, READ)]), object(USER, &[(USER, MODIFY)])] {
            assert!(follows(&link, &system) && follows(&link, &shared));
        }
        // What an administrator creates at the top of a drive.
        let link = object(ADMIN, &[(AUTHENTICATED_USERS, MODIFY)]);
        assert!(follows(&link, &shared) && !follows(&link, &system));
        assert!(!follows(&link, &object(ADMIN, &[(OTHER, MODIFY)])));
        // A drop box in which everyone can create files, but not remove those of others.
        assert!(!follows(&link, &object(ADMIN, &[(AUTHENTICATED_USERS, READ | 6)])));
        // The link of another user.
        let link = object(OTHER, &[(OTHER, MODIFY)]);
        assert!(follows(&link, &object(ADMIN, &[(OTHER, MODIFY)])));
        assert!(follows(&link, &shared) && follows(&link, &object(ADMIN, &[(EVERYONE, GENERIC_ALL)])));
        assert!(!follows(&link, &system) && !follows(&link, &object(USER, &[(USER, MODIFY)])));
        let by_group = object(ADMIN, &[(WindowsObjectSecurity::USERS, MODIFY)]);
        assert!(follows(&link, &by_group) && !follows(&object("S-1-5-21-1-2-3-501", &[]), &by_group));
        // He owns it, and could give himself the rights that it does not show.
        assert!(!follows(&object(OTHER, &[]), &system));

        let guest = object("S-1-5-21-1-2-3-501", &[]);
        assert!(!follows(&guest, &shared));
        let denied = WindowsAce { allow: false, flags: 0, mask: 2, sid: "S-1-5-32-546".to_owned() };
        let mut directory = shared.clone();
        directory.aces.push(denied);
        assert!(!follows(&link, &directory));
        // An unknown entry of a link can mean anybody, and one of a directory nobody.
        let unknown = object(ADMIN, &[("", WindowsObjectSecurity::FULL)]);
        assert!(!follows(&unknown, &shared) && !follows(&unknown, &unknown) && !follows(&link, &unknown));
        // Rights that only new files get, and those of the owner, are no rights of others.
        let mut inherited = object(ADMIN, &[(OTHER, MODIFY), (OWNER_RIGHTS, MODIFY)]);
        inherited.aces[2].flags = WindowsObjectSecurity::INHERIT_ONLY;
        assert!(follows(&inherited, &system) && !follows(&link, &inherited));
    }

    #[test]
    fn a_file_is_removed_only_for_those_who_could_do_that_themselves() {
        const ADMIN: &str = WindowsObjectSecurity::ADMINISTRATORS;
        const FULL: u32 = WindowsObjectSecurity::FULL;
        let removes = |directory: &WindowsObjectSecurity, file: &WindowsObjectSecurity| {
            all_can_remove(directory, file, &[USER.to_owned(), OTHER.to_owned()])
        };
        let both = |mask| object(ADMIN, &[(USER, mask), (OTHER, mask)]);
        // At the top of a drive everybody can create something, but not remove what others have there.
        let top = object(ADMIN, &[(AUTHENTICATED_USERS, MODIFY)]);
        assert!(!removes(&top, &both(READ)) && removes(&top, &both(MODIFY)));
        assert!(!removes(&top, &object(ADMIN, &[(USER, MODIFY)])), "one of them could not");
        assert!(removes(&both(FULL), &both(READ)), "it is in a directory of theirs");
        assert!(removes(&object(ADMIN, &[(USER, FULL)]), &object(ADMIN, &[(OTHER, MODIFY)])));
    }

    /// They have his account, and could lead a process with administrator rights to any place.
    #[test]
    fn links_of_the_user_are_foreign_if_he_has_programs_without_these_rights() {
        let follows = |link: &WindowsObjectSecurity, directory: &WindowsObjectSecurity| {
            all_can_change(directory, &who_can_change(link, None))
        };
        let link = object(USER, &[(USER, MODIFY)]);
        let system = object(TRUSTED_INSTALLER, &[(WindowsObjectSecurity::USERS, READ)]);
        assert!(!follows(&link, &system) && follows(&link, &object(USER, &[(USER, MODIFY)])));
        let link = object(WindowsObjectSecurity::ADMINISTRATORS, &[(WindowsObjectSecurity::USERS, READ)]);
        assert!(follows(&link, &system));
    }

    #[test]
    fn the_target_of_a_link_is_read_from_its_data() {
        let data = |tag: u32, flags: Option<u32>, name: &str| {
            let units: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
            let mut data = tag.to_le_bytes().to_vec();
            // The name for people comes first here, and is another one.
            for value in [0, 0, 4, units.len() as u16, 0, 4] { data.extend(value.to_le_bytes()); }
            data.extend(flags.iter().flat_map(|flags| flags.to_le_bytes()));
            data.extend("xy".encode_utf16().flat_map(u16::to_le_bytes));
            data.extend(units);
            data
        };
        let read = |data: &[u8]| target(data).map(|path| String::from_utf16(&path).unwrap());
        for (name, path) in [
            (r"\??\D:\Data", r"D:\Data"),
            (r"\??\Volume{0a-1}\", r"\\?\Volume{0a-1}\"),
            (r"\??\UNC\server\share\Ordner für alle", r"\\?\UNC\server\share\Ordner für alle"),
        ] {
            assert_eq!(read(&data(0xa000_0003, None, name)).as_deref(), Some(path));
            assert_eq!(read(&data(0xa000_000c, Some(0), name)).as_deref(), Some(path));
        }
        assert_eq!(read(&data(0xa000_000c, Some(1), r"..\Data")).as_deref(), Some(r"..\Data"));
        // Something else, no path for programs, and data that ends too early.
        assert_eq!(read(&data(0xa000_001d, None, r"\??\D:\Data")), None);
        assert_eq!(read(&data(0xa000_0003, None, r"\Device\Mup")), None);
        assert_eq!(read(&data(0xa000_000c, Some(1), "")), None);
        let whole = data(0xa000_0003, None, r"\??\D:\Data");
        for length in 0..whole.len() { assert_eq!(read(&whole[..length]), None); }
    }
}
