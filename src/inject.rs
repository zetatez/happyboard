use anyhow::Result;

pub trait KeyInjector: Send + Sync {
    fn tap_key(&self, key_name: &str) -> Result<()>;
    fn type_text(&self, text: &str, delay_ms: i32) -> Result<()>;
    fn close(&self) -> Result<()>;
}
