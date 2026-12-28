fn member(values: &[i64], label: &str, reps: i64) -> i64 {
    let mut acc: i64 = 0;
    for i in 0..reps {
        acc += values[(i % 8) as usize] * (i % 7 + 1) + label.len() as i64;
    }
    acc
}

fn main() {
    let values = vec![3, 1, 4, 1, 5, 9, 2, 6];
    let a = member(&values, "alpha", 33_554_432);
    let b = member(&values, "omega!", 33_554_432);
    println!("{}", a + b);
}
