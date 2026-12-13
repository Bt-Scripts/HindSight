use std::net::{Ipv4Addr, TcpStream};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use hindsight_core::control::read_connection_file;
use serde_json::{Value, json};
use tungstenite::Message;
use tungstenite::client::IntoClientRequest;

const DEFAULT_SECONDS: u32 = 30;
const REPLY_TIMEOUT: Duration = Duration::from_secs(120);

struct Args {
    port: Option<u16>,
    token: Option<String>,
    seconds: u32,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        port: None,
        token: None,
        seconds: DEFAULT_SECONDS,
    };
    let mut iter = std::env::args().skip(1);
    while let Some(flag) = iter.next() {
        let value = iter
            .next()
            .ok_or_else(|| format!("missing value for {flag}"))?;
        match flag.as_str() {
            "--port" => args.port = Some(value.parse().map_err(|e| format!("bad port: {e}"))?),
            "--token" => args.token = Some(value),
            "--seconds" => args.seconds = value.parse().map_err(|e| format!("bad seconds: {e}"))?,
            other => return Err(format!("unknown flag {other}")),
        }
    }
    Ok(args)
}

fn connection_file_path() -> Result<PathBuf, String> {
    let appdata = std::env::var_os("APPDATA").ok_or("APPDATA is not set")?;
    Ok(PathBuf::from(appdata)
        .join("Hindsight")
        .join("connection.json"))
}

fn resolve(args: &Args) -> Result<(u16, String), String> {
    if let (Some(port), Some(token)) = (args.port, args.token.clone()) {
        return Ok((port, token));
    }
    let path = connection_file_path()?;
    let info = read_connection_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok((
        args.port.unwrap_or(info.port),
        args.token.clone().unwrap_or(info.token),
    ))
}

fn run(args: &Args) -> Result<(), String> {
    let (port, token) = resolve(args)?;
    let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).map_err(|e| e.to_string())?;
    stream
        .set_read_timeout(Some(REPLY_TIMEOUT))
        .map_err(|e| e.to_string())?;
    let request = format!("ws://127.0.0.1:{port}/")
        .into_client_request()
        .map_err(|e| e.to_string())?;
    let (mut ws, _) = tungstenite::client(request, stream).map_err(|e| e.to_string())?;
    let started = Instant::now();
    let message = json!({"type":"save_clip","id":"cli-1","seconds":args.seconds,"token":token});
    ws.send(Message::text(message.to_string()))
        .map_err(|e| e.to_string())?;
    loop {
        let reply = ws.read().map_err(|e| e.to_string())?;
        let Message::Text(text) = reply else { continue };
        println!("[{} ms] {}", started.elapsed().as_millis(), text.as_str());
        let value: Value = serde_json::from_str(text.as_str()).map_err(|e| e.to_string())?;
        if value["type"] == "save_result" || value["type"] == "error" {
            println!("total: {} ms", started.elapsed().as_millis());
            return Ok(());
        }
    }
}

fn main() -> ExitCode {
    let result = parse_args().and_then(|args| run(&args));
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}
