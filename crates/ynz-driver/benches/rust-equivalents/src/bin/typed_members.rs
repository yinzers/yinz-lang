#[path = "../typed_members_run.rs"]
mod typed_members_run;

fn member(values: &[i64], label: &str, reps: i64) -> i64 {
    let mut acc: i64 = 0;
    for i in 0..reps {
        acc += values[(i % 8) as usize] * (i % 7 + 1) + label.len() as i64;
    }
    acc
}

fn main() {
    typed_members_run::run(member);
}
