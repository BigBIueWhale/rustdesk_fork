//! The rule of the installer lets the network reach this program on the usual port. When an
//! administrator chooses another one, the service changes the port in that rule.
//!
//! The rule is not for every port of the program, because anybody at this computer can start it with a
//! port of his own. If an administrator has removed the rule, it does not come back.

use hbb_common::{config::Config, log};
use std::sync::Mutex;
use windows::{
    core::BSTR,
    Win32::{
        NetworkManagement::WindowsFirewall::{INetFwPolicy2, NetFwPolicy2},
        System::Com::{
            CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
        },
    },
};

/// Lets the rule follow the stored ports. The firewall can take its time, so nobody waits for it.
pub(super) fn follow_public_ports() {
    /// The last one to run has read the last change.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let started = std::thread::Builder::new().name("rustdesk-firewall".to_owned()).spawn(|| {
        let _turn = ONE_AT_A_TIME.lock();
        if let Err(err) = let_in(&Config::public_ports()) {
            log::warn!("The firewall rule of the installer does not name the public port: {err}");
        }
    });
    if let Err(err) = started {
        log::error!("The firewall is not told about the public port: {err}");
    }
}

fn let_in(ports: &[u16]) -> windows::core::Result<()> {
    let ports: Vec<_> = ports.iter().map(u16::to_string).collect();
    let ports = BSTR::from(ports.join(","));
    let name = BSTR::from(format!("{} Service", crate::get_app_name()));
    unsafe {
        // This thread ends after it, and with it what COM keeps for it.
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let policy: INetFwPolicy2 = CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER)?;
        let rule = policy.Rules()?.Item(&name)?;
        if rule.LocalPorts()? != ports {
            rule.SetLocalPorts(&ports)?;
        }
    }
    Ok(())
}
