use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CookieData {
    pub name:      String,
    pub value:     String,
    pub domain:    String,
    pub path:      String,
    pub expires:   Option<f64>,
    pub secure:    bool,
    pub http_only: bool,
    pub same_site: String,
}

pub fn load(path: &str) -> Result<Vec<CookieData>, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("Cannot read '{path}': {e}"))?;
    serde_json::from_str::<Vec<CookieData>>(&text)
        .map_err(|e| format!("JSON parse error: {e}"))
}

pub fn save(path: &str, cookies: &[CookieData]) -> Result<(), String> {
    let json = serde_json::to_string_pretty(cookies)
        .map_err(|e| format!("Serialise error: {e}"))?;
    std::fs::write(path, json)
        .map_err(|e| format!("Cannot write '{path}': {e}"))
}