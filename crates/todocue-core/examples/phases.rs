//! Where the time of a board goes: `phases <todocue.sqlite>`.
use std::time::Instant;
use todocue_core::{db, time::SystemClock, Engine};
fn main() {
    let path = std::env::args().nth(1).expect("database path");
    let engine = Engine::new(db::open(Some(path.as_ref()), None).unwrap().db, Box::new(SystemClock), None).unwrap();
    let time = |name: &str, work: &dyn Fn()| {
        work();
        let start = Instant::now();
        (0..50).for_each(|_| work());
        println!("{name}: {:.2?}", start.elapsed() / 50);
    };
    time("open tasks", &|| drop(engine.series_tasks("none")));
    time("list all", &|| drop(engine.list_tasks(&todocue_core::engine::ListQuery::parse(&serde_json::json!({})).unwrap()).unwrap()));
    time("today", &|| drop(engine.today_view().unwrap()));
    time("next", &|| drop(engine.next_view().unwrap()));
    time("board", &|| drop(engine.board().unwrap()));
    time("board as text", &|| drop(engine.board().unwrap().to_string()));
}
