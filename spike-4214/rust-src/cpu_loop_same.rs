fn main() {
    let reps: i64 = 16_777_216;
    let mut acc: i64 = 0;
    let mut i: i64 = 0;
    while i < reps {
        acc = acc + (i % 7) + 1;
        i = i + 1;
    }
    println!("{acc}");
}
