use std::hint::black_box;

pub struct Player {
    x: i64,
    y: i64,
    dx: i64,
    dy: i64,
    health: i64,
    stamina: i64,
    gold: i64,
    level: i64,
}

pub fn run_array_of_structs(count: i64, reps: i64) {
    let players: Vec<Player> = (1..=count)
        .map(|i| Player {
            x: i,
            y: 2 * i,
            dx: 1,
            dy: 1,
            health: 100,
            stamina: 50,
            gold: 7,
            level: 3,
        })
        .collect();
    let mut acc: i64 = 0;
    for _ in 0..reps {
        for p in &players {
            acc += p.x + p.y;
        }
    }
    let cold_total: i64 = players
        .iter()
        .map(|p| p.dx + p.dy + p.health + p.stamina + p.gold + p.level)
        .sum();
    black_box(cold_total);
    println!("{acc}");
}
