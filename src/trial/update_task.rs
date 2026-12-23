//! The task that lets Windows Installer undo an update that a power cut has interrupted. See `platform::windows::trial`.

pub(crate) const NAME: &str = "RustDeskUpdate";
/// The system and the administrators may do everything, and nobody else anything.
const ACCESS: &str = "O:SYG:SYD:P(A;;FA;;;SY)(A;;FA;;;BA)";

/// Whatever Windows Installer does, it first undoes an update that was interrupted. So the task asks it to look after each
/// of the two `products`, of which Windows knows one at least. `/fp` only brings back files that are missing, and there are
/// none then, so it needs no package.
///
/// Windows Installer has the file `OPEN` until an installation is over. Without it, the task does nothing: a repair would
/// start the service, which the owner may have stopped. It deletes itself then, and Windows does that when it `expires`.
///
/// `system` is the folder System32.
pub(crate) fn definition(system: &str, products: &[&str], expires: &str) -> Option<String> {
    const OPEN: &str = r#""%SystemRoot%\Installer\inprogressinstallinfo.ipi""#;
    let is_code = |product: &&str| {
        let inner = product.strip_prefix('{').and_then(|product| product.strip_suffix('}'));
        inner.is_some_and(|inner| inner.len() == 36 && inner.chars().all(|c| c.is_ascii_hexdigit() || c == '-'))
    };
    if products.is_empty() || !products.iter().all(is_code) {
        return None;
    }
    let step = |arguments: String| format!("<Exec><Command>{system}\\cmd.exe</Command><Arguments>/d /c {arguments}</Arguments></Exec>");
    let steps = products.iter().map(|product| {
        step(format!(r#"if exist {OPEN} start "" /wait "{system}\msiexec.exe" /fp {product} /qn REBOOT=ReallySuppress"#))
    });
    let last = step(format!(r#"if not exist {OPEN} "{system}\schtasks.exe" /delete /tn {NAME} /f"#));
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
        steps.chain([last]).collect::<String>()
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
        let task = definition(r"C:\Windows\System32", &[FORMER, NEW], "2027-01-22T12:00:00").unwrap();
        let steps: Vec<_> = task.split("<Exec>").skip(1).collect();
        assert_eq!(steps.len(), 3);
        for (step, product) in steps.iter().zip([FORMER, NEW]) {
            assert!(step.contains("/c if exist ") && step.contains(&format!("/fp {product} ")), "{step}");
        }
        assert!(steps[2].contains("/c if not exist ") && steps[2].contains("/delete"));
        // Nothing in it may end the text of the file.
        assert!(!steps.iter().any(|step| step.contains('&')));
        for wrong in ["", "{}", "{6706E91E-18E9-5020-BD79-FC75B68D6E40} /x", "{6706E91E-18E9-5020-BD79-FC75B68D6E4<}"] {
            assert!(definition("", &[FORMER, wrong], "").is_none(), "{wrong}");
        }
        assert!(definition("", &[], "").is_none());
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
