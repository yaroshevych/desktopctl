use super::*;

pub fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(u64::MAX as u128) as u64)
        .unwrap_or(0)
}

pub fn derive_title(prompt: &str) -> String {
    truncate_one_line(prompt, TITLE_MAX_CHARS)
}

pub fn truncate_one_line(text: &str, max_chars: usize) -> String {
    let mut value = String::new();
    let mut emitted = 0;
    let mut overflow = false;
    let mut pending_space = false;
    for character in text.chars() {
        if character.is_whitespace() {
            pending_space = emitted > 0;
            continue;
        }
        if pending_space {
            if emitted < max_chars {
                value.push(' ');
                emitted += 1;
            } else {
                overflow = true;
                break;
            }
            pending_space = false;
        }
        if emitted < max_chars {
            value.push(character);
            emitted += 1;
        } else {
            overflow = true;
            break;
        }
    }
    if overflow {
        let suffix = "…";
        if max_chars <= suffix.chars().count() {
            suffix.chars().take(max_chars).collect()
        } else {
            format!(
                "{}{}",
                value.chars().take(max_chars - 1).collect::<String>(),
                suffix
            )
        }
    } else {
        value
    }
}
