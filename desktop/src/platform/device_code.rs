//! A one-time code from the paired device a host's MFA Device names
//! (`ContinuityService.requestOTP`), asked through the Apple services.
//!
//! The services answer on the main thread only, so each call is carried
//! there and back. The request lasts as long as the other device's does
//! (90 seconds), polled every two; a login that gives up withdraws it. The
//! code is a secret: it is handed back, never logged.

use serde_json::Value;

/// Why no code came back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodeProblem {
    /// No services, no trusted device here, or no verified host key.
    Unreachable,
    /// The device was asked and did not answer with a code in time.
    Failed,
}

/// What answered.
#[derive(Debug, PartialEq, Eq)]
pub enum DeviceCode {
    /// A code from the device the host names.
    Code(String),
    /// The device named is this one: its own seed answers.
    ThisDevice,
}

/// How a started request was answered.
#[derive(Debug, PartialEq, Eq)]
enum Started {
    Waiting(String),
    ThisDevice,
}

/// `otpRequest`'s reply: a request to collect later, or this device.
fn started(reply: &Value) -> Result<Started, CodeProblem> {
    if reply["local"] == Value::Bool(true) {
        return Ok(Started::ThisDevice);
    }
    let id = reply["id"].as_str().filter(|id| !id.is_empty()).ok_or(CodeProblem::Failed)?;
    Ok(Started::Waiting(id.to_owned()))
}

/// `otpResult`'s reply: `None` while the device has not answered. A code
/// is six or eight digits, as the device sends one; anything else is no code.
fn collected(reply: &Value) -> Option<Result<String, CodeProblem>> {
    if reply["waiting"] == Value::Bool(true) {
        return None;
    }
    let code = reply["code"].as_str().filter(|code| {
        matches!(code.len(), 6 | 8) && code.bytes().all(|byte| byte.is_ascii_digit())
    });
    Some(code.map(str::to_owned).ok_or(CodeProblem::Failed))
}

#[cfg(target_os = "macos")]
pub use mac::device_code;

/// No other device to ask here.
#[cfg(not(target_os = "macos"))]
pub async fn device_code(_host: &str, _fingerprint: &str) -> Result<DeviceCode, CodeProblem> {
    Err(CodeProblem::Unreachable)
}

#[cfg(target_os = "macos")]
mod mac {
    use std::time::{Duration, Instant};

    use serde_json::{Value, json};

    use super::{CodeProblem, DeviceCode, Started, collected, started};
    use crate::platform::mac::later;

    /// The other device's request expires after 90 seconds; a little more
    /// lets its last answer arrive.
    const LIMIT: Duration = Duration::from_secs(95);
    /// How often the answer is looked for (`requestOTP` reads every two).
    const POLL: Duration = Duration::from_secs(2);

    /// Asks the device the host `host` names for a code, for the host key
    /// `fingerprint` the login just verified. From any tokio task.
    pub async fn device_code(host: &str, fingerprint: &str) -> Result<DeviceCode, CodeProblem> {
        let request = json!({"action":"otpRequest","host":host,"fingerprint":fingerprint});
        let reply = on_main(request).await.map_err(|error| {
            eprintln!("tether-desktop: device code: {error}");
            CodeProblem::Unreachable
        })?;
        let id = match started(&reply)? {
            Started::ThisDevice => return Ok(DeviceCode::ThisDevice),
            Started::Waiting(id) => id,
        };
        let _withdrawn = Withdraw(id.clone());
        let deadline = Instant::now() + LIMIT;
        while Instant::now() < deadline {
            tokio::time::sleep(POLL).await;
            let reply = on_main(json!({"action":"otpResult","id":id})).await.map_err(|error| {
                eprintln!("tether-desktop: device code: {error}");
                CodeProblem::Failed
            })?;
            if let Some(answer) = collected(&reply) {
                return answer.map(DeviceCode::Code);
            }
        }
        Err(CodeProblem::Failed)
    }

    /// A service call made on the main thread, awaited from anywhere.
    async fn on_main(request: Value) -> Result<Value, String> {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        later(move || {
            let _ = sender.send(crate::platform::apple_service(&request));
        });
        match receiver.await {
            Ok(Some(reply)) => reply,
            Ok(None) => Err("Apple services are not available.".to_owned()),
            Err(_) => Err("Apple services did not answer.".to_owned()),
        }
    }

    /// Withdraws a request nobody will collect: the login ended, or it was
    /// answered. Withdrawing an answered one does nothing.
    struct Withdraw(String);

    impl Drop for Withdraw {
        fn drop(&mut self) {
            let id = std::mem::take(&mut self.0);
            later(move || {
                let _ = crate::platform::apple_service(&json!({"action":"otpCancel","id":id}));
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_request_is_collected_later_or_answered_here() {
        assert_eq!(started(&json!({"id":"R1"})), Ok(Started::Waiting("R1".into())));
        assert_eq!(started(&json!({"local":true})), Ok(Started::ThisDevice));
        for bad in [json!({}), json!({"id":""}), json!({"id":7}), json!(null)] {
            assert_eq!(started(&bad), Err(CodeProblem::Failed), "{bad}");
        }
    }

    #[test]
    fn only_six_or_eight_digits_are_a_code() {
        assert_eq!(collected(&json!({"waiting":true})), None);
        assert_eq!(collected(&json!({"code":"123456"})), Some(Ok("123456".into())));
        assert_eq!(collected(&json!({"code":"12345678"})), Some(Ok("12345678".into())));
        for bad in ["12345", "1234567", "12345a", "１２３４５６", ""] {
            assert_eq!(collected(&json!({"code":bad})), Some(Err(CodeProblem::Failed)), "{bad}");
        }
        assert_eq!(collected(&json!({})), Some(Err(CodeProblem::Failed)));
    }
}
