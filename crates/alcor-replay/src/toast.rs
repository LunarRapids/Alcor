use crate::AUMID;
use std::sync::Arc;
use windows::core::{HSTRING, IInspectable, Interface};
use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::{
    ToastActivatedEventArgs, ToastNotification, ToastNotificationManager,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};

pub fn today_local_date_string() -> String {
    unsafe {
        let st = GetLocalTime();
        format!("{:04}-{:02}-{:02}", st.wYear, st.wMonth, st.wDay)
    }
}

pub fn should_show_dc_toast(suppressed_date: Option<&str>) -> bool {
    let today = today_local_date_string();
    suppressed_date != Some(today.as_str())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DcToastAction {
    SuppressToday,
    DisableReplay,
}

/// Sends an interactive Windows Toast notification via registered AUMID `local.alcor.app`
/// when power switches from AC to DC while Instant Replay is active.
pub fn show_dc_power_toast<F>(on_action: F)
where
    F: Fn(DcToastAction) + Send + Sync + 'static,
{
    let cb = Arc::new(on_action);
    std::thread::Builder::new()
        .name("alcor-toast".to_string())
        .spawn(move || {
            struct RoGuard(bool);
            impl Drop for RoGuard {
                fn drop(&mut self) {
                    if self.0 {
                        unsafe { RoUninitialize() };
                    }
                }
            }
            let _ro = RoGuard(unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_ok());
            let xml_str = r#"<toast launch="action=open">
  <visual>
    <binding template="ToastGeneric">
      <text>已切换为电池供电（即时回放运行中）</text>
      <text>硬件捕获与编码会增加笔记本离电功耗，是否继续保持即时回放？</text>
    </binding>
  </visual>
  <actions>
    <action content="今日内不再提示" arguments="suppress_today" activationType="foreground" />
    <action content="关闭即时回放" arguments="disable_replay" activationType="foreground" />
  </actions>
</toast>"#;

            let Ok(doc) = XmlDocument::new() else {
                return;
            };
            if doc.LoadXml(&HSTRING::from(xml_str)).is_err() {
                return;
            }
            let Ok(toast) = ToastNotification::CreateToastNotification(&doc) else {
                return;
            };

            let cb_act = cb.clone();
            let _ = toast.Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(
                move |_, args| {
                    if let Some(insp) = args.as_ref() {
                        if let Ok(act_args) = insp.cast::<ToastActivatedEventArgs>() {
                            if let Ok(arg_str) = act_args.Arguments() {
                                match arg_str.to_string_lossy().as_str() {
                                    "suppress_today" => cb_act(DcToastAction::SuppressToday),
                                    "disable_replay" => cb_act(DcToastAction::DisableReplay),
                                    _ => {}
                                }
                            }
                        }
                    }
                    Ok(())
                },
            ));

            if let Ok(notifier) =
                ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(AUMID))
            {
                let _ = notifier.Show(&toast);
            }
        })
        .ok();
}
