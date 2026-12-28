use std::thread;

const REPS: i64 = 33_554_432;

fn member(values: &[i64], label: &str, reps: i64) -> i64 {
    let first = values[0];
    let last = values[7];
    let width = label.len() as i64;
    let mut acc: i64 = 0;
    for i in 0..reps {
        acc += (first + i % 7) * last + width;
    }
    acc
}

fn main() {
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
