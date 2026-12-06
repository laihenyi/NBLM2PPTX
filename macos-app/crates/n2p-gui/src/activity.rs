//! 轉換期間告訴系統「使用者正在等這件事」，防止背景降速或系統休眠。
//!
//! - macOS：`NSActivityUserInitiated` 關掉 App Nap 並防止系統閒置睡眠。
//! - Windows：`SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED)` 防止閒置休眠。

#[cfg(target_os = "macos")]
mod imp {
    use objc2::rc::Retained;
    use objc2::runtime::{NSObjectProtocol, ProtocolObject};
    use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};

    pub struct Activity(Retained<ProtocolObject<dyn NSObjectProtocol>>);

    impl Activity {
        pub fn begin(reason: &str) -> Self {
            let token = NSProcessInfo::processInfo().beginActivityWithOptions_reason(
                NSActivityOptions::UserInitiated,
                &NSString::from_str(reason),
            );
            Self(token)
        }
    }

    impl Drop for Activity {
        fn drop(&mut self) {
            // SAFETY: 這個物件就是 beginActivityWithOptions:reason: 回傳的那一個
            unsafe { NSProcessInfo::processInfo().endActivity(&self.0) };
        }
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use windows::Win32::System::Power::{
        ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
    };

    pub struct Activity;

    impl Activity {
        pub fn begin(_reason: &str) -> Self {
            unsafe {
                let _ = SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED);
            }
            Self
        }
    }

    impl Drop for Activity {
        fn drop(&mut self) {
            unsafe {
                let _ = SetThreadExecutionState(ES_CONTINUOUS);
            }
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod imp {
    pub struct Activity;

    impl Activity {
        pub fn begin(_reason: &str) -> Self {
            Self
        }
    }
}

/// 存活期間維持活動；離開作用域時結束。
pub use imp::Activity;
