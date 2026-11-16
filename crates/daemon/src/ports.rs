//! The two things the daemon needs from the machine: which chats exist, and a way to post text into one.
use local::LocalChat;

pub trait Agents: Send + Sync {
    fn list(&self) -> Vec<LocalChat>;
}

/// Blocking: posts `text` into the chat named `chat`, signed as `sender`.
pub trait Courier: Send + Sync {
    fn deliver(&self, sender: &str, chat: &str, text: &str) -> Result<(), String>;
}

#[cfg(any(test, feature = "fakes"))]
pub mod fakes {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    use local::LocalChat;

    use super::{Agents, Courier};

    #[derive(Default)]
    pub struct FakeAgents(pub Mutex<Vec<LocalChat>>);
    impl FakeAgents {
        pub fn with(names: &[&str]) -> FakeAgents {
            FakeAgents(Mutex::new(names.iter().map(|n| LocalChat { name: (*n).into(), session_id: format!("id-{n}"), busy: false, app: false }).collect()))
        }
    }
    impl Agents for FakeAgents { fn list(&self) -> Vec<LocalChat> { self.0.lock().unwrap().clone() } }

    #[derive(Default)]
    pub struct FakeCourier { pub sent: Mutex<Vec<(String, String, String)>>, pub fail: AtomicBool }
    impl Courier for FakeCourier {
        fn deliver(&self, sender: &str, chat: &str, text: &str) -> Result<(), String> {
            if self.fail.load(Ordering::Relaxed) { return Err("fake failure".into()); }
            self.sent.lock().unwrap().push((sender.into(), chat.into(), text.into()));
            Ok(())
        }
    }
}
