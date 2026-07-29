use anyhow::Result;
use std::sync::Arc;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WindowInfo {
    pub window_id: i64,
    pub title: String,
    pub app_id: String,
    pub process_name: String,
    pub pid: i32,
}

pub type FocusCallback = Arc<dyn Fn(WindowInfo) + Send + Sync>;

pub trait WindowFocusMonitor: Send + Sync {
    fn start(&self, on_change: FocusCallback) -> Result<()>;
    fn stop(&self) -> Result<()>;
}
