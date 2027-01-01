//! Something to time: a call that does no work, so that what it takes is the
//! crossing between the page and the shell (`docs/Stats and debug.md`).

/// No answer is longer, whatever is asked for.
const MOST: usize = 1 << 20;

/// Answers with `bytes` of text. It is async, as the reads it stands in for
/// will be.
#[tauri::command]
pub async fn round_trip(bytes: usize) -> String {
    filler(bytes)
}

fn filler(bytes: usize) -> String {
    "x".repeat(bytes.min(MOST))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_answer_is_as_long_as_asked_up_to_a_limit() {
        assert_eq!(round_trip(0).await, "");
        assert_eq!(round_trip(100).await.len(), 100);
        assert_eq!(round_trip(usize::MAX).await.len(), MOST);
    }
}
