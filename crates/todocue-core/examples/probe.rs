//! Start-up cost on an existing database: `probe <todocue.sqlite>`.
use std::time::Instant;
use todocue_core::{db, time::SystemClock, Engine};

fn main() {
    let start = Instant::now();
    let path = std::env::args().nth(1).expect("database path");
    let opened = db::open(Some(path.as_ref()), None).expect("open");
    let engine = Engine::new(opened.db, Box::new(SystemClock), None).expect("engine");
    let ready = start.elapsed();
    let board = engine.board().expect("board").to_string();
    println!("ready {ready:.1?}, first board {:.1?} ({} bytes)", start.elapsed(), board.len());
    if std::env::args().nth(2).is_some() {
        std::thread::sleep(std::time::Duration::from_secs(4));
    }
}
