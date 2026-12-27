//! Run a command in a site and stream its output lines as progress (Electron's runInSite in
//! src/engine/orchestrator.ts: every non-empty trimmed line of stdout and stderr goes to
//! onProgress as it arrives; Octane's and Reverb's installs use it).

use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};

use crate::base::progress::Recorder;

/// Lines kept for the failure message (the last ones, as the old `output()` path did).
const TAIL_LINES: usize = 8;

async fn pump<R: AsyncRead + Unpin>(stream: Option<R>, rec: Recorder, kept: std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    use crate::base::sync::Lock;
    let Some(stream) = stream else { return };
    let mut lines = BufReader::new(stream).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        // A progress bar redraws with \r: each redraw is its own line, as split(/\r?\n/) would
        // not do, but only the text matters here.
        for part in line.split('\r') {
            let t = part.trim();
            if !t.is_empty() {
                rec.say(t, None);
                let mut k = kept.guard();
                k.push(t.to_string());
                if k.len() > TAIL_LINES * 4 {
                    let cut = k.len() - TAIL_LINES;
                    k.drain(..cut);
                }
            }
        }
    }
}

/// Spawn `cmd` with piped output, send its lines to `rec`, and wait. A non-zero exit is
/// "<binary> exited with code N: <last lines>".
pub async fn run(mut cmd: tokio::process::Command, binary_label: &str, rec: &Recorder) -> Result<(), String> {
    use crate::base::sync::Lock;
    cmd.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let kept = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let out = pump(child.stdout.take(), rec.clone(), kept.clone());
    let err = pump(child.stderr.take(), rec.clone(), kept.clone());
    let (_, _, status) = tokio::join!(out, err, child.wait());
    let status = status.map_err(|e| e.to_string())?;
    if status.success() {
        return Ok(());
    }
    let k = kept.guard();
    let tail = k[k.len().saturating_sub(TAIL_LINES)..].join("\n");
    Err(format!("{binary_label} exited with code {}: {tail}", status.code().unwrap_or(-1)))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn streams_lines_and_names_the_failure() {
        let rec = Recorder::default();
        let mut cmd = tokio::process::Command::new("sh");
        cmd.args(["-c", "echo one; echo '  two  ' >&2; echo; printf 'a\\rb\\n'; exit 3"]);
        let err = run(cmd, "sh", &rec).await.unwrap_err();
        let mut lines = rec.lines();
        lines.sort();
        assert_eq!(lines, vec!["a", "b", "one", "two"]);
        assert!(err.starts_with("sh exited with code 3: "), "{err}");
    }

    #[tokio::test]
    async fn success_is_ok() {
        let rec = Recorder::default();
        let mut cmd = tokio::process::Command::new("sh");
        cmd.args(["-c", "echo done"]);
        run(cmd, "sh", &rec).await.unwrap();
        assert_eq!(rec.lines(), vec!["done"]);
    }
}
