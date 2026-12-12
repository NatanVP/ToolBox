use serde_json::{Value, json};
use std::{
    error::Error,
    io::{BufRead, Read},
    os::unix::process::CommandExt,
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};
use zbus::blocking::{Connection, Proxy, connection::Builder};
const NAME: &str = "dev.toolbox.Spike";
const PLUGIN: &str = "toolbox-spike-09";
type Result<T> = std::result::Result<T, Box<dyn Error>>;
struct Bridge {
    commands: async_channel::Receiver<String>,
    reports: mpsc::Sender<Value>,
}
#[zbus::interface(name = "dev.toolbox.Spike")]
impl Bridge {
    async fn next(&self) -> String {
        futures_lite::future::race(self.commands.recv(), async {
            async_io::Timer::after(Duration::from_secs(10)).await;
            Ok("\"idle\"".into())
        })
        .await
        .unwrap_or_else(|_| "\"stop\"".into())
    }
    fn report(&self, payload: &str) {
        if let Ok(v) = serde_json::from_str(payload) {
            let _ = self.reports.send(v);
        }
    }
}
fn scripting(c: &Connection) -> zbus::Result<Proxy<'_>> {
    Proxy::new(c, "org.kde.KWin", "/Scripting", "org.kde.kwin.Scripting")
}
struct Cleanup(Connection, std::path::PathBuf);
impl Drop for Cleanup {
    fn drop(&mut self) {
        if let Ok(p) = scripting(&self.0) {
            let _: zbus::Result<bool> = p.call("unloadScript", &(PLUGIN,));
        }
        let _ = std::fs::remove_file(&self.1);
    }
}
fn request(
    tx: &async_channel::Sender<String>,
    rx: &mpsc::Receiver<Value>,
    command: &str,
    counts: &mut std::collections::BTreeMap<String, usize>,
) -> Result<(Value, f64)> {
    let start = Instant::now();
    tx.send_blocking(serde_json::to_string(command)?)?;
    loop {
        let v = rx.recv_timeout(Duration::from_secs(3))?;
        let kind = v["kind"].as_str().unwrap_or("unknown");
        *counts.entry(kind.into()).or_default() += 1;
        if kind == "active" || kind == "fullscreen" {
            println!(
                "{}",
                json!({"event":kind,"fullScreen":v["data"]["fullScreen"],"output":v["data"]["output"],"caption_is_string":v["data"]["caption"].is_string(),"resource_class_is_string":v["data"]["resourceClass"].is_string(),"pid_is_number":v["data"]["pid"].is_number()})
            );
        }
        if kind == "error" {
            return Err(format!("script error: {}", v["data"]).into());
        }
        if kind == "reply" {
            return Ok((v["data"].clone(), start.elapsed().as_secs_f64() * 1000.0));
        }
    }
}
fn percentile(sorted: &[f64], percent: usize) -> f64 {
    sorted[(sorted.len() * percent).div_ceil(100).saturating_sub(1)]
}
fn process_ticks(pid: u32) -> Result<u64> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/stat"))?;
    let fields: Vec<_> = s
        .rsplit_once(") ")
        .ok_or("invalid stat")?
        .1
        .split_whitespace()
        .collect();
    Ok(fields[11].parse::<u64>()? + fields[12].parse::<u64>()?)
}
fn main() -> Result<()> {
    let mode = std::env::args().nth(1).unwrap_or_default();
    if mode == "--guardian" {
        let c = Connection::session()?;
        c.request_name_with_flags(
            "dev.toolbox.Spike.Guardian",
            zbus::fdo::RequestNameFlags::DoNotQueue.into(),
        )?;
        println!("guardian_ready");
        let mut data = Vec::new();
        std::io::stdin().read_to_end(&mut data)?;
        let p = scripting(&c)?;
        let removed: bool = p.call("unloadScript", &(PLUGIN,))?;
        if let Some(path) = std::env::args().nth(2) {
            let _ = std::fs::remove_file(path);
        }
        eprintln!("guardian_unloaded={removed}");
        return Ok(());
    }
    let (tx, commands) = async_channel::bounded(1);
    let (reports, rx) = mpsc::channel();
    // Acquire bus name before touching a script: a competing process must fail safely.
    let c = Builder::session()?
        .serve_at("/dev/toolbox/Spike", Bridge { commands, reports })?
        .build()?;
    let ownership =
        c.request_name_with_flags(NAME, zbus::fdo::RequestNameFlags::DoNotQueue.into())?;
    if ownership != zbus::fdo::RequestNameReply::PrimaryOwner {
        return Err("another spike owns dev.toolbox.Spike".into());
    }
    let runtime_path = std::env::current_dir()?.join(format!(".runtime-{}.js", std::process::id()));
    std::fs::write(&runtime_path, include_str!("../bridge.js"))?;
    let mut guardian = Command::new(std::env::current_exe()?)
        .arg("--guardian")
        .arg(&runtime_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .process_group(0)
        .spawn()?;
    let lease = guardian.stdin.take().ok_or("guardian stdin unavailable")?;
    let mut acknowledgement = String::new();
    std::io::BufReader::new(
        guardian
            .stdout
            .take()
            .ok_or("guardian stdout unavailable")?,
    )
    .read_line(&mut acknowledgement)?;
    if acknowledgement.trim() != "guardian_ready" {
        let _ = std::fs::remove_file(&runtime_path);
        return Err("guardian failed to acquire cleanup lock".into());
    }
    let _cleanup = Cleanup(c.clone(), runtime_path.clone());
    let p = scripting(&c)?;
    let stale: bool = p.call("isScriptLoaded", &(PLUGIN,))?;
    if stale {
        let _: bool = p.call("unloadScript", &(PLUGIN,))?;
    }
    let file = std::fs::canonicalize(&runtime_path)?;
    let id: i32 = p.call(
        "loadScript",
        &(file.to_str().ok_or("non-UTF8 path")?, PLUGIN),
    )?;
    if id < 0 {
        return Err("loadScript failed".into());
    }
    let script_path = format!("/Scripting/Script{id}");
    let script = Proxy::new(
        &c,
        "org.kde.KWin",
        script_path.as_str(),
        "org.kde.kwin.Script",
    )?;
    let _: () = script.call("run", &())?;
    let ready = rx.recv_timeout(Duration::from_secs(3))?;
    if ready["kind"] != "ready" {
        return Err("script not ready".into());
    }
    let duplicate: i32 = p.call("loadScript", &(file.to_str().ok_or("path")?, PLUGIN))?;
    println!(
        "{}",
        json!({"script_id":id,"duplicate_load_result":duplicate,"pid":std::process::id(),"ready_fields":ready["data"].as_object().map(|x| x.keys().collect::<Vec<_>>())})
    );
    if mode == "--wait" {
        loop {
            std::thread::sleep(Duration::from_secs(1));
        }
    }
    let mut counts = std::collections::BTreeMap::new();
    let (snapshot, _) = request(&tx, &rx, "snapshot", &mut counts)?;
    println!(
        "{}",
        json!({"window_count":snapshot["windows"].as_array().map(Vec::len),"initial_fullscreen":snapshot["active"]["fullScreen"]})
    );
    let mut latency = Vec::new();
    let mut cursor = Value::Null;
    for _ in 0..100 {
        let (v, ms) = request(&tx, &rx, "cursor", &mut counts)?;
        cursor = v;
        latency.push(ms);
    }
    latency.sort_by(f64::total_cmp);
    println!(
        "{}",
        json!({"queries":100,"cursor":cursor,"rtt_ms_p50":percentile(&latency,50),"rtt_ms_p99":percentile(&latency,99),"rtt_ms_max":latency[99]})
    );
    for cmd in [
        "fullscreen-on",
        "fullscreen-restore",
        "focus-other",
        "focus-previous",
        "restore",
    ] {
        let (v, ms) = request(&tx, &rx, cmd, &mut counts)?;
        // Never print real captions, PIDs or app identities from the desktop.
        println!(
            "{}",
            json!({"command":cmd,"rtt_ms":ms,"fullScreen":v.get("fullScreen"),"found":v.get("found"),"activated":v.get("activated"),"restored":v.get("restored")})
        );
        std::thread::sleep(Duration::from_millis(200));
    }
    let (settled, _) = request(&tx, &rx, "snapshot", &mut counts)?;
    println!(
        "{}",
        json!({"settled_original_focus":settled["active"]["id"] == snapshot["active"]["id"],"settled_original_fullscreen":settled["active"]["fullScreen"] == snapshot["active"]["fullScreen"]})
    );
    // Drain event messages before idle measurement, without polling the cursor.
    while let Ok(v) = rx.try_recv() {
        *counts
            .entry(v["kind"].as_str().unwrap_or("unknown").into())
            .or_default() += 1;
    }
    let start_ticks = process_ticks(std::process::id())?;
    let guardian_start_ticks = process_ticks(guardian.id())?;
    let start = Instant::now();
    std::thread::sleep(Duration::from_secs(12));
    let delta = process_ticks(std::process::id())? - start_ticks;
    let guardian_delta = process_ticks(guardian.id())? - guardian_start_ticks;
    let guardian_status = std::fs::read_to_string(format!("/proc/{}/status", guardian.id()))?;
    let guardian_rss = guardian_status
        .lines()
        .find(|l| l.starts_with("VmRSS:"))
        .unwrap_or("missing");
    let status = std::fs::read_to_string("/proc/self/status")?;
    let rss = status
        .lines()
        .find(|l| l.starts_with("VmRSS:"))
        .unwrap_or("VmRSS missing");
    println!(
        "{}",
        json!({"idle_seconds":start.elapsed().as_secs_f64(),"cpu_ticks":delta,"guardian_cpu_ticks":guardian_delta,"guardian_rss":guardian_rss,"rss":rss,"event_counts":counts})
    );
    let (_, after_idle_ms) = request(&tx, &rx, "cursor", &mut counts)?;
    println!(
        "{}",
        json!({"cursor_after_idle_ok":true,"rtt_ms":after_idle_ms})
    );
    let removed: bool = p.call("unloadScript", &(PLUGIN,))?;
    let remaining: bool = p.call("isScriptLoaded", &(PLUGIN,))?;
    println!("{}", json!({"unloaded":removed,"remaining":remaining}));
    drop(lease);
    guardian.wait()?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nearest_rank_percentile() {
        let values: Vec<f64> = (1..=100).map(f64::from).collect();
        assert_eq!(percentile(&values, 50), 50.0);
        assert_eq!(percentile(&values, 99), 99.0);
    }
}
