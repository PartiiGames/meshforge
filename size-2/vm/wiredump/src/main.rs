// wiredump CORPUS OUT: how this meshforge reads each line. Public API only, so it builds against any version.
use meshforge::command::{Command, Session};
use serde::Deserialize;
use serde_json::Value;
use std::io::{BufRead, Write};
// The newest way this version has to read a Value; the scripts switch the arm under test to Command::from_json.
fn rd(v: &Value) -> Result<Command, serde_json::Error> { Command::deserialize(v) }
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mut o = std::io::BufWriter::new(std::fs::File::create(&a[2]).unwrap());
    let (mut ok, mut bad, mut ran) = (0u64, 0u64, 0u64);
    for l in std::io::BufReader::new(std::fs::File::open(&a[1]).unwrap()).lines() {
        let l = l.unwrap();
        let t = serde_json::from_str::<Command>(&l);
        let v = serde_json::from_str::<serde_json::Value>(&l);
        let c = v.as_ref().ok().map(rd);
        let own = v.as_ref().ok().map(|v| serde_json::from_value::<Command>(v.clone()));
        let one = |r: &Result<Command, serde_json::Error>| match r { Ok(c) => format!("OK {c:?} {}", serde_json::to_string(c).unwrap()), Err(e) => format!("ERR {e} {:?} {}:{}", e.classify(), e.line(), e.column()) };
        // A refused command's whole reply (code, field, expected, hints); a fresh session.
        let reply = match &c { Some(Ok(_)) => { ok += 1; String::new() } _ => { bad += 1; ran += 1; Session::new().apply_json(&l) } };
        writeln!(o, "{}\t{}\t{}\t{}", one(&t), c.as_ref().map(one).unwrap_or_default(), own.as_ref().map(one).unwrap_or_default(), reply).unwrap();
    }
    println!("accepted {ok}, refused {bad}, replies compared {ran}");
}
