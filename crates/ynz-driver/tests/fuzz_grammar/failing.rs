use super::groups::{GroupKind, GroupValue};
use super::Builder;

pub(super) fn failing_axis_enabled() -> bool {
    std::env::var("YNZ_FUZZ_FAILING_MEMBERS").is_ok()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    FailingCpu,
    FailingIo,
    QuickCpu,
    SlowText,
    SlowNames,
    IoShort,
    IoNap,
    IoNapText,
}

struct Member {
    value: GroupValue,
    bound_name: String,
}

impl Builder {
    pub(super) fn declare_failing_fns(&mut self) {
        let holds_string = self.rng.one_in(2);
        let fail_loop = self.rng.range(1000, 1_000_000);
        let fail_io_pause = if self.rng.one_in(2) { 1 } else { 100 };
        let slow_loop = self.rng.range(6_000_000, 16_000_000);
        let nap_pause = if self.rng.one_in(2) { 50 } else { 600 };
        self.settle_ms = if nap_pause == 600 || slow_loop > 10_000_000 {
            4000
        } else {
            2000
        };

        let name_local = if holds_string {
            "  let name: String = `ab`.toUpperCase()\n"
        } else {
            ""
        };
        let name_use = if holds_string { "  print(name)\n" } else { "" };
        let failure_line = "  let broken = total / n\n";
        self.extra_fns.push(format!(
            "function failCpu0(n: Int) -> Int {{\n{name_local}  let total = 0\n  let i = 0\n  while (i < {fail_loop}) {{\n    total = (total * 31 + i) % 1000003\n    i = i + 1\n  }}\n{failure_line}{name_use}  return broken\n}}\n\n"
        ));
        self.extra_fns.push(format!(
            "function failIo0(n: Int) -> Int {{\n  wait sleep({fail_io_pause})\n  let broken = 100 / n\n  return broken\n}}\n\n"
        ));
        self.extra_fns.push(format!(
            "function slowText0(n: Int) -> String {{\n  let name: String = `ab`.toUpperCase()\n  let total = 0\n  let i = 0\n  while (i < {slow_loop}) {{\n    total = (total * 31 + i) % 1000003\n    i = i + 1\n  }}\n  if (total < 0) {{\n    return `never`\n  }}\n  return name\n}}\n\n"
        ));
        self.extra_fns.push(format!(
            "function slowNames0(n: Int) -> Array<String> {{\n  let names: Array<String> = [`a`.toUpperCase(), `b`.toUpperCase()]\n  let total = 0\n  let i = 0\n  while (i < {slow_loop}) {{\n    total = (total * 31 + i) % 1000003\n    i = i + 1\n  }}\n  if (total < 0) {{\n    return [`never`]\n  }}\n  return names\n}}\n\n"
        ));
        self.extra_fns.push(format!(
            "function nap0(n: Int) -> Int {{\n  wait sleep({nap_pause})\n  return n + 1\n}}\n\n"
        ));
        self.extra_fns.push(
            "function napText0(n: Int) -> String {\n  wait sleep(10)\n  let name: String = `cd`.toUpperCase()\n  return name\n}\n\n"
                .to_string(),
        );
    }

    pub(super) fn plant_failing_group(&mut self, kind: GroupKind) {
        let fused = kind == GroupKind::Fused;
        let member_count = 2 + self.rng.below(3);
        let mut slots: Vec<Slot> = Vec::new();
        let failing_is_io = fused && self.rng.one_in(2);
        slots.push(if failing_is_io {
            Slot::FailingIo
        } else {
            Slot::FailingCpu
        });
        if fused && !failing_is_io {
            let io_choices = [Slot::IoShort, Slot::IoNap, Slot::IoNapText];
            slots.push(*self.rng.pick(&io_choices));
        }
        while slots.len() < member_count {
            let cpu_choices = [
                Slot::QuickCpu,
                Slot::QuickCpu,
                Slot::SlowText,
                Slot::SlowNames,
            ];
            let io_choices = [Slot::IoShort, Slot::IoNap, Slot::IoNapText];
            if fused && self.rng.one_in(3) {
                slots.push(*self.rng.pick(&io_choices));
            } else {
                slots.push(*self.rng.pick(&cpu_choices));
            }
        }
        for slot in (1..slots.len()).rev() {
            let other = self.rng.below(slot + 1);
            slots.swap(slot, other);
        }

        let mut used_io: Vec<&'static str> = Vec::new();
        let mut used_fetch: Vec<String> = Vec::new();
        let mut members: Vec<Member> = Vec::new();
        for slot in slots {
            let bound_name = self.fresh("grp");
            let literal = self.int_lit();
            let (callee, value, argument) = match slot {
                Slot::FailingCpu => ("failCpu0".to_string(), GroupValue::Int, "0".to_string()),
                Slot::FailingIo => ("failIo0".to_string(), GroupValue::Int, "0".to_string()),
                Slot::QuickCpu => {
                    let index = self.rng.below(self.group_fns.len());
                    let group_fn = &self.group_fns[index];
                    (group_fn.name.clone(), group_fn.value, literal)
                }
                Slot::SlowText => ("slowText0".to_string(), GroupValue::Text, literal),
                Slot::SlowNames => ("slowNames0".to_string(), GroupValue::Array, literal),
                Slot::IoShort => {
                    let free: Vec<String> = self
                        .io_fns
                        .iter()
                        .map(|(name, _)| name.clone())
                        .filter(|name| !used_fetch.contains(name))
                        .collect();
                    if free.is_empty() {
                        ("nap0".to_string(), GroupValue::Int, literal)
                    } else {
                        let chosen = self.rng.pick(&free).clone();
                        used_fetch.push(chosen.clone());
                        (chosen, GroupValue::Int, literal)
                    }
                }
                Slot::IoNap => ("nap0".to_string(), GroupValue::Int, literal),
                Slot::IoNapText => ("napText0".to_string(), GroupValue::Text, literal),
            };
            if matches!(slot, Slot::IoNap | Slot::IoNapText) {
                let key: &'static str = if slot == Slot::IoNap {
                    "nap0"
                } else {
                    "napText0"
                };
                if used_io.contains(&key) {
                    let replacement = self.rng.below(self.group_fns.len());
                    let (replacement_name, replacement_value) = {
                        let group_fn = &self.group_fns[replacement];
                        (group_fn.name.clone(), group_fn.value)
                    };
                    self.push(format!("let {bound_name} = {replacement_name}(1)"));
                    members.push(Member {
                        value: replacement_value,
                        bound_name,
                    });
                    continue;
                }
                used_io.push(key);
            }
            self.push(format!("let {bound_name} = {callee}({argument})"));
            members.push(Member {
                value,
                bound_name,
            });
        }
        for member in members {
            let name = &member.bound_name;
            let line = match member.value {
                GroupValue::Int => format!("print({name}.toString())"),
                GroupValue::Array => format!("print({name}.count().toString())"),
                GroupValue::Text => format!("print({name})"),
            };
            self.push(line);
        }
    }
}
