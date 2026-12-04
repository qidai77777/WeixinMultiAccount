use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::account::{Runtime, RuntimeMap};
use crate::config::Config;

pub struct AppState {
    pub config: Arc<Config>,
    pub runtime: RuntimeMap,
}

impl AppState {
    pub fn new() -> Self {
        let config = Arc::new(Config::new());
        let runtime: RuntimeMap = Arc::new(Mutex::new(HashMap::<String, Runtime>::new()));
        config.log("INFO", "应用启动");
        Self { config, runtime }
    }
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}
