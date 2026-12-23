//! The task that lets Windows Installer undo an update that a power cut has interrupted. See `platform::windows::trial`.

pub(crate) const NAME: &str = "RustDeskUpdate";
/// The system and the administrators may do everything, and nobody else anything.
const ACCESS: &str = "O:SYG:SYD:P(A;;FA;;;SY)(A;;FA;;;BA)";

/// Whatever Windows Installer does, it first undoes an update that was interrupted. So the task asks it to look after each
/// of the two `products`, of which Windows knows one at least. `/fp` only brings back files that are missing, and there are
/// none then, so it needs no package.
///
/// Windows Installer has the file `OPEN` until an installation is over. Without it, the task only deletes itself, and Windows
/// does that when it `expires`. With it, a `service` of the new version may already run, or just be starting. It is stopped
/// before the way back, so that no file is in use, and in any case after it. Then the one of the version before starts. One
/// that the owner has stopped ends again by itself.
///
/// `system` is the folder System32.
pub(crate) fn definition(system: &str, products: [&str; 2], service: &str, expires: &str) -> Option<String> {
    const OPEN: &str = r#""%SystemRoot%\Installer\inprogressinstallinfo.ipi""#;
    let is_code = |product: &&str| {
        let inner = product.strip_prefix('{').and_then(|product| product.strip_suffix('}'));
        inner.is_some_and(|inner| inner.len() == 36 && inner.chars().all(|c| c.is_ascii_hexdigit() || c == '-'))
    };
    let is_name = !service.is_empty() && service.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    if !products.iter().all(is_code) || !is_name {
        return None;
    }
    let repair = |product| format!(r#"start "" /wait "{system}\msiexec.exe" /fp {product} /qn REBOOT=ReallySuppress"#);
    let stop = format!(r#""{system}\net.exe" stop {service}"#);
    let step = |command: String| {
        let command = command.replace('&', "&amp;");
        format!("<Exec><Command>{system}\\cmd.exe</Command><Arguments>/d /c {command}</Arguments></Exec>")
    };
    let steps = [
        step(format!(
            r#"if exist {OPEN} ({stop} & {} & (if exist {OPEN} {}) & {stop} & "{system}\sc.exe" start {service})"#,
            repair(products[0]),
            repair(products[1])
        )),
        step(format!(r#"if not exist {OPEN} "{system}\schtasks.exe" /delete /tn {NAME} /f"#)),
    ];
    Some(format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>If the power has failed during an update of RustDesk, this brings back the version before.</Description>
    <SecurityDescriptor>{ACCESS}</SecurityDescriptor>
  </RegistrationInfo>
  <Triggers><BootTrigger><EndBoundary>{expires}</EndBoundary></BootTrigger></Triggers>
  <Principals><Principal id="Author"><UserId>S-1-5-18</UserId><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
  <Settings>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <DeleteExpiredTaskAfter>PT0S</DeleteExpiredTaskAfter>
  </Settings>
  <Actions Context="Author">{}</Actions>
</Task>
"#,
        steps.concat()
    ))
}

/// Whether nobody else can change what has these access rights, in the text form of Windows. The owner always can.
pub(crate) fn belongs_to_administrators(sddl: &str) -> bool {
    const TRUSTED: [&str; 4] = ["SY", "BA", "S-1-5-18", "S-1-5-32-544"];
    const READING: [&str; 4] = ["FR", "GR", "FRFX", "0x1200a9"];
    let Some((owner, rest)) = sddl.strip_prefix("O:").and_then(|sddl| sddl.split_once("G:")) else {
        return false;
    };
    let Some((_, entries)) = rest.split_once("D:") else { return false };
    let entries = entries.split("S:").next().unwrap_or_default();
    let Some(first) = entries.find('(') else { return false };
    let is_harmless = |entry: &str| {
        let fields: Vec<_> = entry.split(';').collect();
        let [kind, _, rights, _, _, who] = fields[..] else { return false };
        kind == "D" || kind == "A" && (TRUSTED.contains(&who) || READING.contains(&rights))
    };
    TRUSTED.contains(&owner)
        && entries[first..].split('(').skip(1).all(|entry| entry.strip_suffix(')').is_some_and(is_harmless))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FORMER: &str = "{6706E91E-18E9-5020-BD79-FC75B68D6E40}";
    const NEW: &str = "{B775B714-2C32-5F9C-8223-E9B0C466EE6D}";

    #[test]
    fn the_task_asks_for_both_products_and_takes_nothing_else() {
        let define = |products, service| definition(r"C:\Windows\System32", products, service, "2027-01-22T12:00:00");
        let task = define([FORMER, NEW], "RustDesk").unwrap();
        let steps: Vec<_> = task.split("<Exec>").skip(1).collect();
        assert_eq!(steps.len(), 2);
        let stop = r#""C:\Windows\System32\net.exe" stop RustDesk"#;
        let place = |text: &str| steps[0].find(text).unwrap_or_else(|| panic!("{text} is missing in {}", steps[0]));
        assert!(steps[0].contains("/c if exist "));
        assert!(place(&format!("/fp {FORMER} ")) < place(&format!("/fp {NEW} ")));
        // These have to come after both, and must not depend on the second one.
        let rest = format!(") &amp; {stop} &amp; \"C:\\Windows\\System32\\sc.exe\" start RustDesk)");
        assert!(place(&format!("/fp {NEW} ")) < place(&rest));
        assert!(place(stop) < place("msiexec.exe"));
        assert!(steps[1].contains("/c if not exist ") && steps[1].contains("/delete"));
        // The text of the file must not end early.
        assert!(!task.replace("&amp;", "").contains('&'));
        for wrong in ["", "{}", "{6706E91E-18E9-5020-BD79-FC75B68D6E40} /x", "{6706E91E-18E9-5020-BD79-FC75B68D6E4<}"] {
            assert!(define([FORMER, wrong], "RustDesk").is_none(), "{wrong}");
        }
        for wrong in ["", "RustDesk & x", "<"] {
            assert!(define([FORMER, NEW], wrong).is_none(), "{wrong}");
        }
    }

    #[test]
    fn only_administrators_can_change_the_task() {
        assert!(belongs_to_administrators(ACCESS));
        assert!(belongs_to_administrators("O:BAG:SYD:AI(A;ID;FA;;;SY)(A;ID;FA;;;BA)(A;;FR;;;S-1-5-21-1-2-3-1001)"));
        assert!(belongs_to_administrators("O:SYG:SYD:P(A;;FA;;;SY)S:AI(AU;SAFA;FA;;;WD)"));
        for open in [
            // The one who has made it before is still the owner, or can still write.
            "O:S-1-5-21-1-2-3-1001G:SYD:P(A;;FA;;;SY)(A;;FA;;;BA)",
            "O:SYG:SYD:P(A;;FA;;;SY)(A;;FA;;;S-1-5-21-1-2-3-1001)",
            "O:SYG:SYD:(A;;0x1301bf;;;AU)",
            "O:SYG:SYD:(OA;;FA;;;SY)",
            "O:SYG:SYD:(A;;FA;;;SY",
            // Without entries, or without a list, everybody may do everything.
            "O:SYG:SYD:NO_ACCESS_CONTROL",
            "O:SYG:SY",
            "D:(A;;FA;;;SY)",
            "",
        ] {
            assert!(!belongs_to_administrators(open), "{open}");
        }
    }
}
