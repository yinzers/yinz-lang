// Rust array-of-structs twin of sweep/yinz/soa_physics_large.ynz: 1024 Player values of 8 i64
// fields in a Vec, x+y read-accumulated over the whole Vec, repeated 16,384 times (16.8M element
// visits). total = reps * 3 * n(n+1)/2.

#[allow(dead_code)]
struct Player {
    x: i64,
    y: i64,
    dx: i64,
    dy: i64,
    health: i64,
    stamina: i64,
    gold: i64,
    level: i64,
}

fn main() {
    let players: Vec<Player> = (1..=1024)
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
    let reps: i64 = 16_384;
    let mut acc: i64 = 0;
    for _ in 0..reps {
        for p in &players {
            acc += p.x + p.y;
        }
    }
    println!("{acc}");
}
