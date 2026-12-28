use std::thread;

pub const REPS: i64 = 33_554_432;

pub fn run(member: impl Fn(&[i64], &str, i64) -> i64 + Sync) {
    let values = vec![3, 1, 4, 1, 5, 9, 2, 6];
    let first = String::from("alpha");
    let second = String::from("omega!");
    let (a, b) = thread::scope(|scope| {
        let spawned = scope.spawn(|| member(&values, &first, REPS));
        let on_this_thread = member(&values, &second, REPS);
        (spawned.join().expect("member panicked"), on_this_thread)
    });
    println!("{}", a + b);
}
