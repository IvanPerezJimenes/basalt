/// Render an anyhow error chain without repeating causes that are already
/// contained in an outer message (sqlx's `Display` embeds its source).
pub fn error_text(err: &anyhow::Error) -> String {
    let mut parts: Vec<String> = Vec::new();
    for cause in err.chain() {
        let text = cause.to_string();
        if text.trim().is_empty() {
            continue;
        }
        if parts
            .iter()
            .any(|prev| prev.contains(&text) || text.contains(prev.as_str()))
        {
            continue;
        }
        parts.push(text);
    }
    parts.join(": ")
}
