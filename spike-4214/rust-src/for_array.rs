fn main() {
    let nums: Vec<i64> = (0..1024).collect();
    let mut acc: i64 = 0;
    for _ in 0..16384 {
        for n in &nums {
            acc += *n;
        }
    }
    println!("{acc}");
}
