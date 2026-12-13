//! Non-blocking upstream schema-drift canary (`cargo xtask check-upstream-schemas`).

use anyhow::{Context, Result, bail};
use serde_json::Value;

const USER_AGENT: &str = "WarMon-canary/0.1.0 (+https://github.com/warmon-app/warmon)";

pub fn check_upstream_schemas() -> Result<()> {
    let client = reqwest::blocking::Client::builder()
        .user_agent(USER_AGENT)
        .timeout(std::time::Duration::from_secs(30))
        .build()?;

    let mut failures = Vec::new();

    // 1. warframe.market /v2/versions
    match probe_wfm_versions(&client) {
        Ok(ver) => println!("[canary] OK  WFM /v2/versions -> {ver}"),
        Err(e) => failures.push(format!("WFM /v2/versions: {e}")),
    }

    // 2. DE Public Export index_en.txt.lzma (HEAD / range)
    match probe_de_public_export(&client) {
        Ok(size) => println!("[canary] OK  DE Public Export index_en.txt.lzma ({size} bytes)"),
        Err(e) => failures.push(format!("DE Public Export: {e}")),
    }

    // 3. WFCD drops info.json
    match probe_wfcd_drops(&client) {
        Ok(hash) => println!("[canary] OK  WFCD drops info.json (hash={hash})"),
        Err(e) => failures.push(format!("WFCD drops: {e}")),
    }

    // 4. @wfcd/items package.json
    match probe_wfcd_items(&client) {
        Ok(ver) => println!("[canary] OK  @wfcd/items@latest (version={ver})"),
        Err(e) => failures.push(format!("@wfcd/items: {e}")),
    }

    // 5. browse.wf/arbys.txt
    match probe_browse_arbys(&client) {
        Ok(lines) => println!("[canary] OK  browse.wf/arbys.txt ({lines} entries)"),
        Err(e) => failures.push(format!("browse.wf/arbys.txt: {e}")),
    }

    // 6. DE WorldState
    match probe_de_worldstate(&client) {
        Ok(keys) => println!("[canary] OK  DE worldState.php ({keys} top-level keys)"),
        Err(e) => failures.push(format!("DE worldState.php: {e}")),
    }

    if !failures.is_empty() {
        bail!(
            "upstream schema drift detected:\n - {}",
            failures.join("\n - ")
        );
    }
    println!("[canary] All 6 upstream schemas healthy.");
    Ok(())
}

fn probe_wfm_versions(client: &reqwest::blocking::Client) -> Result<String> {
    let json: Value = client
        .get("https://api.warframe.market/v2/versions")
        .header("Platform", "pc")
        .header("Language", "en")
        .send()?
        .error_for_status()?
        .json()?;
    let items_ver = json
        .pointer("/data/collections/items")
        .and_then(Value::as_str)
        .context("missing `/data/collections/items`")?;
    let rivens_ver = json
        .pointer("/data/collections/rivens")
        .and_then(Value::as_str)
        .context("missing `/data/collections/rivens`")?;
    Ok(format!("items={items_ver}, rivens={rivens_ver}"))
}

fn probe_de_public_export(client: &reqwest::blocking::Client) -> Result<usize> {
    let bytes = client
        .get("https://origin.warframe.com/PublicExport/index_en.txt.lzma")
        .send()?
        .error_for_status()?
        .bytes()?;
    if bytes.len() < 16 {
        bail!(
            "index_en.txt.lzma unexpectedly small: {} bytes",
            bytes.len()
        );
    }
    Ok(bytes.len())
}

fn probe_wfcd_drops(client: &reqwest::blocking::Client) -> Result<String> {
    let json: Value = client
        .get("https://drops.warframestat.us/data/info.json")
        .send()?
        .error_for_status()?
        .json()?;
    let hash = json
        .get("hash")
        .and_then(Value::as_str)
        .context("missing `hash` field")?;
    Ok(hash.to_owned())
}

fn probe_wfcd_items(client: &reqwest::blocking::Client) -> Result<String> {
    let json: Value = client
        .get("https://cdn.jsdelivr.net/npm/@wfcd/items@latest/package.json")
        .send()?
        .error_for_status()?
        .json()?;
    let version = json
        .get("version")
        .and_then(Value::as_str)
        .context("missing `version` field")?;
    Ok(version.to_owned())
}

fn probe_browse_arbys(client: &reqwest::blocking::Client) -> Result<usize> {
    let text = client
        .get("https://browse.wf/arbys.txt")
        .send()?
        .error_for_status()?
        .text()?;
    let valid_lines = text
        .lines()
        .filter(|l| {
            l.split_once(',')
                .is_some_and(|(ts, node)| ts.parse::<i64>().is_ok() && !node.is_empty())
        })
        .count();
    if valid_lines < 24 {
        bail!("expected >= 24 arbitration entries, got {valid_lines}");
    }
    Ok(valid_lines)
}

fn probe_de_worldstate(client: &reqwest::blocking::Client) -> Result<usize> {
    let text = client
        .get("https://api.warframe.com/cdn/worldState.php")
        .send()?
        .error_for_status()?
        .text()?;
    let json: Value = serde_json::from_str(&text).context("worldState.php not valid JSON")?;
    let obj = json.as_object().context("worldState root is not object")?;
    for required in ["VoidTraders", "ActiveMissions", "SyndicateMissions"] {
        if !obj.contains_key(required) {
            bail!("worldState.php missing expected key `{required}`");
        }
    }
    Ok(obj.len())
}
