#[path = "../typed_members_run.rs"]
mod typed_members_run;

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
    typed_members_run::run(member);
}
