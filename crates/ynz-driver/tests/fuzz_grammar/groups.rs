use super::axis::Axis;
use super::Builder;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GroupKind {
    PureCpu,
    Fused,
    NestedPureCpu,
    LoopedPureCpu,
    LoopedFused,
}

impl GroupKind {
    const ALL: [GroupKind; 3] = [
        GroupKind::PureCpu,
        GroupKind::Fused,
        GroupKind::NestedPureCpu,
    ];

    pub fn is_looped(self) -> bool {
        matches!(self, GroupKind::LoopedPureCpu | GroupKind::LoopedFused)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GroupScope {
    Entrypoint,
    Host,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PlantedGroup {
    pub kind: GroupKind,
    pub scope: GroupScope,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GroupValue {
    Int,
    Array,
    Text,
}

pub struct GroupFn {
    pub name: String,
    pub value: GroupValue,
    pub loop_bound: i64,
    pub addend: i64,
}

pub struct HostFn {
    pub name: String,
    pub body_lines: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MemberClass {
    Cpu,
    Suspending,
}

pub(super) struct GroupMember {
    pub(super) bound_name: String,
    pub(super) value: GroupValue,
    pub(super) array_len: usize,
}

impl GroupFn {
    pub fn render(&self) -> String {
        let GroupFn {
            name,
            loop_bound,
            addend,
            ..
        } = self;
        match self.value {
            GroupValue::Int => format!(
                "function {name}(n: Int) -> Int {{\n  let acc = {addend}\n  let i = 0\n  while (i < {loop_bound}) {{\n    acc = acc + i + n\n    i = i + 1\n  }}\n  return acc\n}}\n\n"
            ),
            GroupValue::Array => format!(
                "function {name}(n: Int) -> Array<Int> {{\n  let out: Array<Int> = [n]\n  let i = 0\n  while (i < {loop_bound}) {{\n    out.add(i + n)\n    i = i + 1\n  }}\n  return out\n}}\n\n"
            ),
            GroupValue::Text => format!(
                "function {name}(n: Int) -> String {{\n  let out = `n${{n.toString()}}`\n  let i = 0\n  while (i < {loop_bound}) {{\n    out = `${{out}}.${{i.toString()}}`\n    i = i + 1\n  }}\n  return out\n}}\n\n"
            ),
        }
    }

    fn result_array_len(&self) -> usize {
        self.loop_bound as usize + 1
    }
}

impl Builder {
    pub(super) fn declare_group_fns(&mut self) {
        let count = 2 + self.rng.below(2);
        for i in 0..count {
            let value = match self.rng.below(4) {
                0 => GroupValue::Array,
                1 => GroupValue::Text,
                _ => GroupValue::Int,
            };
            let prefix = match value {
                GroupValue::Int => "spin",
                GroupValue::Array => "build",
                GroupValue::Text => "label",
            };
            let loop_bound = self.rng.range(4, 24);
            let addend = self.rng.range(0, 9);
            self.group_fns.push(GroupFn {
                name: format!("{prefix}{i}"),
                value,
                loop_bound,
                addend,
            });
        }
    }

    pub(super) fn draw_group_plan(&mut self) {
        match self.axis {
            Axis::Baseline => {}
            Axis::FailingMember => {
                self.planted = Some(PlantedGroup {
                    kind: GroupKind::Fused,
                    scope: GroupScope::Host,
                });
                return;
            }
            Axis::LongRunningMember => {
                let kind = if self.rng.one_in(2) {
                    GroupKind::PureCpu
                } else {
                    GroupKind::Fused
                };
                self.planted = Some(PlantedGroup {
                    kind,
                    scope: GroupScope::Host,
                });
                return;
            }
            Axis::GroupInLoop => {
                let kind = if self.rng.one_in(2) {
                    GroupKind::LoopedPureCpu
                } else {
                    GroupKind::LoopedFused
                };
                let scope = if self.rng.one_in(2) {
                    GroupScope::Entrypoint
                } else {
                    GroupScope::Host
                };
                self.planted = Some(PlantedGroup { kind, scope });
                return;
            }
        }
        let kind = *self.rng.pick(&GroupKind::ALL);
        let scope = match self.rng.below(20) {
            0..=5 => return,
            6..=12 => GroupScope::Entrypoint,
            _ => GroupScope::Host,
        };
        self.planted = Some(PlantedGroup { kind, scope });
    }

    pub(super) fn declare_hosts(&mut self) {
        let Some(PlantedGroup {
            kind,
            scope: GroupScope::Host,
        }) = self.planted
        else {
            return;
        };
        let name = "host0".to_string();
        let body_lines = self.build_in_fresh_scope(|builder| builder.build_host_body(kind));
        self.hosts.push(HostFn { name, body_lines });
    }

    fn build_in_fresh_scope(&mut self, build: impl FnOnce(&mut Self)) -> Vec<String> {
        let outer_body = std::mem::take(&mut self.body);
        let outer_ints = std::mem::take(&mut self.ints);
        let outer_arrays = std::mem::take(&mut self.arrays);
        let outer_maps = std::mem::take(&mut self.maps);
        let outer_wait_io = std::mem::replace(&mut self.allow_wait_io, false);
        let outer_tally = std::mem::replace(&mut self.allow_tally, false);
        build(self);
        self.allow_wait_io = outer_wait_io;
        self.allow_tally = outer_tally;
        self.maps = outer_maps;
        self.arrays = outer_arrays;
        self.ints = outer_ints;
        std::mem::replace(&mut self.body, outer_body)
    }

    fn build_host_body(&mut self, kind: GroupKind) {
        let seed_name = self.fresh("v");
        let seed_value = self.int_lit();
        self.push(format!("let {seed_name} = {seed_value}"));
        self.ints.push(seed_name);
        for _ in 0..self.rng.below(4) {
            self.emit_statement();
        }
        match self.axis {
            Axis::FailingMember => self.plant_failing_group(kind, true),
            Axis::LongRunningMember => self.plant_failing_group(kind, false),
            Axis::Baseline | Axis::GroupInLoop => {
                self.plant_group(kind);
                for _ in 0..self.rng.below(4) {
                    self.emit_statement();
                }
            }
        }
    }

    pub(super) fn plant_group(&mut self, kind: GroupKind) {
        match kind {
            GroupKind::PureCpu => {
                let members = self.emit_group_members(false, "");
                self.use_group_members_top_level(members);
            }
            GroupKind::Fused => {
                let members = self.emit_group_members(true, "");
                self.use_group_members_top_level(members);
            }
            GroupKind::NestedPureCpu => self.plant_nested_group(),
            GroupKind::LoopedPureCpu => self.plant_looped_group(false),
            GroupKind::LoopedFused => self.plant_looped_group(true),
        }
    }

    fn plant_looped_group(&mut self, fused: bool) {
        let counter = self.fresh("round");
        let rounds = 2 + self.rng.below(3);
        self.push(format!("let {counter} = 0"));
        self.push(format!("while ({counter} < {rounds}) {{"));
        let members = self.emit_group_members(fused, "  ");
        for member in &members {
            let line = print_member(member);
            self.push(format!("  {line}"));
        }
        self.push(format!("  {counter} = {counter} + 1"));
        self.push("}".to_string());
    }

    fn plant_nested_group(&mut self) {
        let gate = self.fresh("gate");
        let gate_value = self.int_lit();
        let threshold = self.rng.range(0, 9);
        self.push(format!("let {gate} = {gate_value}"));
        self.push(format!("if ({gate} > {threshold}) {{"));
        let members = self.emit_group_members(false, "  ");
        for member in &members {
            let line = print_member(member);
            self.push(format!("  {line}"));
        }
        self.push("}".to_string());
        self.ints.push(gate);
    }

    fn emit_group_members(&mut self, fused: bool, indent: &str) -> Vec<GroupMember> {
        let member_count = 2 + self.rng.below(3);
        let mut classes = vec![MemberClass::Cpu; member_count];
        if fused {
            let suspending_slots = 1 + self.rng.below(self.io_fns.len().min(member_count - 1));
            classes = (0..member_count)
                .map(|slot| {
                    if slot < suspending_slots {
                        MemberClass::Suspending
                    } else {
                        MemberClass::Cpu
                    }
                })
                .collect();
            for slot in (1..member_count).rev() {
                let other = self.rng.below(slot + 1);
                classes.swap(slot, other);
            }
        }
        let arguments_pool = self.ints.clone();
        let mut unused_io_fns: Vec<String> = self.io_fns.iter().map(|(n, _)| n.clone()).collect();
        let mut members = Vec::new();
        for class in classes {
            let argument = if !arguments_pool.is_empty() && self.rng.one_in(2) {
                self.rng.pick(&arguments_pool).clone()
            } else {
                self.int_lit()
            };
            let bound_name = self.fresh("grp");
            let (callee, value, array_len) = match class {
                MemberClass::Cpu => {
                    let index = self.rng.below(self.group_fns.len());
                    let group_fn = &self.group_fns[index];
                    (
                        group_fn.name.clone(),
                        group_fn.value,
                        group_fn.result_array_len(),
                    )
                }
                MemberClass::Suspending => {
                    let index = self.rng.below(unused_io_fns.len());
                    (unused_io_fns.remove(index), GroupValue::Int, 0)
                }
            };
            self.push(format!("{indent}let {bound_name} = {callee}({argument})"));
            members.push(GroupMember {
                bound_name,
                value,
                array_len,
            });
        }
        members
    }

    fn use_group_members_top_level(&mut self, members: Vec<GroupMember>) {
        for member in members {
            let line = print_member(&member);
            self.push(line);
            match member.value {
                GroupValue::Int => self.ints.push(member.bound_name),
                GroupValue::Array => self.arrays.push((member.bound_name, member.array_len)),
                GroupValue::Text => {}
            }
        }
    }
}

pub(super) fn print_member(member: &GroupMember) -> String {
    let name = &member.bound_name;
    match member.value {
        GroupValue::Int => format!("print({name}.toString())"),
        GroupValue::Array => format!("print({name}.count().toString())"),
        GroupValue::Text => format!("print({name})"),
    }
}
