// Hand-written struct-of-arrays twin of sweep/yinz/soa_physics_large.ynz: the same 1024 players
// with one Vec per field, x+y read-accumulated over the hot fields only, repeated 16,384 times.
// total = reps * 3 * n(n+1)/2.

#[allow(dead_code)]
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
    let reps: i64 = 16_384;
    let mut acc: i64 = 0;
    for _ in 0..reps {
        for (x, y) in players.x.iter().zip(&players.y) {
            acc += x + y;
        }
    }
    println!("{acc}");
}
