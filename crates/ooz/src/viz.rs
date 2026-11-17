//! `ooz viz`: the explorer page built from the real store (placeholder until the template lands).

use crate::Client;
use anyhow::Result;
use std::path::{Path, PathBuf};

pub async fn write(c: &Client, out: &Path) -> Result<PathBuf> {
    let records = c.get("/v1/records").await?;
    let html = format!(
        "<!doctype html><meta charset=utf-8><title>ooz store</title><pre id=r></pre><script>const R={};document.getElementById('r').textContent=JSON.stringify(R,null,1)</script>",
        serde_json::to_string(&records)?.replace("</", "<\\/")
    );
    std::fs::write(out, html)?;
    Ok(out.canonicalize()?)
}
