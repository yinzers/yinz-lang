use std::hint::black_box;

struct Players {
    x: Vec<i64>,
    y: Vec<i64>,
    dx: Vec<i64>,
    dy: Vec<i64>,
    health: Vec<i64>,
    stamina: Vec<i64>,
    gold: Vec<i64>,
    level: Vec<i64>,
}

fn main() {
    let count: i64 = 1024;
    let reps: i64 = 16_384;
    let players = Players {
        x: (1..=count).collect(),
        y: (1..=count).map(|i| 2 * i).collect(),
        dx: vec![1; count as usize],
        dy: vec![1; count as usize],
        health: vec![100; count as usize],
        stamina: vec![50; count as usize],
        gold: vec![7; count as usize],
        level: vec![3; count as usize],
    };
    let mut acc: i64 = 0;
    for _ in 0..reps {
        for (x, y) in players.x.iter().zip(&players.y) {
            acc += x + y;
        }
    }
    let cold_total: i64 = [
        &players.dx,
        &players.dy,
        &players.health,
        &players.stamina,
        &players.gold,
        &players.level,
    ]
    .iter()
    .map(|column| column.iter().sum::<i64>())
    .sum();
    black_box(cold_total);
    println!("{acc}");
}
