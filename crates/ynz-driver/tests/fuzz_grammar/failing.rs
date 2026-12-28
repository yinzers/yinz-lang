use super::groups::{print_member, GroupKind, GroupMember, GroupValue};
use super::Builder;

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

const SLOW_LOOP_RANGE: (i64, i64) = (1_000_000, 3_000_000);
const FAILING_LOOP_RANGE: (i64, i64) = (1000, 1_000_000);
const LONG_NAP_MILLIS: i64 = 600;
const SHORT_NAP_MILLIS: i64 = 50;

impl Builder {
    pub(super) fn declare_failing_fns(&mut self) {
        let holds_string = self.rng.one_in(2);
        let failing_loop = self.rng.range(FAILING_LOOP_RANGE.0, FAILING_LOOP_RANGE.1);
        let failing_io_pause = if self.rng.one_in(2) { 1 } else { 100 };
        let slow_loop = self.rng.range(SLOW_LOOP_RANGE.0, SLOW_LOOP_RANGE.1);
        let nap_pause = if self.rng.one_in(2) {
            SHORT_NAP_MILLIS
        } else {
            LONG_NAP_MILLIS
        };

        let name_local = if holds_string {
            "  let name: String = `ab`.toUpperCase()\n"
        } else {
            ""
        };
        let name_use = if holds_string { "  print(name)\n" } else { "" };
        self.failing_fn_pool.push((
            "failCpu0",
            format!(
            "function failCpu0(n: Int) -> Int {{\n{name_local}  let total = 0\n  let i = 0\n  while (i < {failing_loop}) {{\n    total = (total * 31 + i) % 1000003\n    i = i + 1\n  }}\n  let broken = total / n\n{name_use}  return broken\n}}\n\n"
            ),
        ));
        self.failing_fn_pool.push((
            "failIo0",
            format!(
            "function failIo0(n: Int) -> Int {{\n  wait sleep({failing_io_pause})\n  let broken = 100 / n\n  return broken\n}}\n\n"
            ),
        ));
        self.failing_fn_pool.push((
            "slowText0",
            format!(
            "function slowText0(n: Int) -> String {{\n  let name: String = `ab`.toUpperCase()\n  let total = 0\n  let i = 0\n  while (i < {slow_loop}) {{\n    total = (total * 31 + i) % 1000003\n    i = i + 1\n  }}\n  if (total < 0) {{\n    return `never`\n  }}\n  return name\n}}\n\n"
            ),
        ));
        self.failing_fn_pool.push((
            "slowNames0",
            format!(
            "function slowNames0(n: Int) -> Array<String> {{\n  let names: Array<String> = [`a`.toUpperCase(), `b`.toUpperCase()]\n  let total = 0\n  let i = 0\n  while (i < {slow_loop}) {{\n    total = (total * 31 + i) % 1000003\n    i = i + 1\n  }}\n  if (total < 0) {{\n    return [`never`]\n  }}\n  return names\n}}\n\n"
            ),
        ));
        self.failing_fn_pool.push((
            "nap0",
            format!(
            "function nap0(n: Int) -> Int {{\n  wait sleep({nap_pause})\n  return n + 1\n}}\n\n"
            ),
        ));
        self.failing_fn_pool.push((
            "napText0",
            "function napText0(n: Int) -> String {\n  wait sleep(10)\n  let name: String = `cd`.toUpperCase()\n  return name\n}\n\n"
                .to_string(),
        ));
    }

    fn use_failing_fn(&mut self, name: &str) {
        if let Some(position) = self
            .failing_fn_pool
            .iter()
            .position(|(pooled_name, _)| *pooled_name == name)
        {
            let (_, source) = self.failing_fn_pool.remove(position);
            self.extra_fns.push(source);
        }
    }

    pub(super) fn plant_failing_group(&mut self, kind: GroupKind, one_member_fails: bool) {
        let fused = kind == GroupKind::Fused;
        let member_count = 2 + self.rng.below(3);
        let io_choices = [Slot::IoShort, Slot::IoNap, Slot::IoNapText];
        let mut slots: Vec<Slot> = Vec::new();
        let failing_is_io = one_member_fails && fused && self.rng.one_in(2);
        slots.push(if failing_is_io {
            Slot::FailingIo
        } else if one_member_fails {
            Slot::FailingCpu
        } else if self.rng.one_in(2) {
            Slot::SlowText
        } else {
            Slot::SlowNames
        });
        if fused && !failing_is_io {
            slots.push(*self.rng.pick(&io_choices));
        }
        while slots.len() < member_count {
            let cpu_choices = [
                Slot::QuickCpu,
                Slot::QuickCpu,
                Slot::SlowText,
                Slot::SlowNames,
            ];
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

        let mut used_naps: Vec<&'static str> = Vec::new();
        let mut used_fetches: Vec<String> = Vec::new();
        let mut members: Vec<GroupMember> = Vec::new();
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
                    let unused: Vec<String> = self
                        .io_fns
                        .iter()
                        .map(|(name, _)| name.clone())
                        .filter(|name| !used_fetches.contains(name))
                        .collect();
                    if unused.is_empty() {
                        ("nap0".to_string(), GroupValue::Int, literal)
                    } else {
                        let chosen = self.rng.pick(&unused).clone();
                        used_fetches.push(chosen.clone());
                        (chosen, GroupValue::Int, literal)
                    }
                }
                Slot::IoNap => ("nap0".to_string(), GroupValue::Int, literal),
                Slot::IoNapText => ("napText0".to_string(), GroupValue::Text, literal),
            };
            if matches!(slot, Slot::IoNap | Slot::IoNapText) {
                let nap_name: &'static str = if slot == Slot::IoNap {
                    "nap0"
                } else {
                    "napText0"
                };
                if used_naps.contains(&nap_name) {
                    let replacement = self.rng.below(self.group_fns.len());
                    let (replacement_name, replacement_value, replacement_len) = {
                        let group_fn = &self.group_fns[replacement];
                        (
                            group_fn.name.clone(),
                            group_fn.value,
                            group_fn.loop_bound as usize + 1,
                        )
                    };
                    self.push(format!("let {bound_name} = {replacement_name}(1)"));
                    members.push(GroupMember {
                        bound_name,
                        value: replacement_value,
                        array_len: replacement_len,
                    });
                    continue;
                }
                used_naps.push(nap_name);
            }
            self.use_failing_fn(&callee);
            self.push(format!("let {bound_name} = {callee}({argument})"));
            members.push(GroupMember {
                bound_name,
                value,
                array_len: 0,
            });
        }
        for member in &members {
            let line = print_member(member);
            self.push(line);
        }
    }
}
