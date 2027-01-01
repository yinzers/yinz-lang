use std::collections::BTreeMap;

const WHAT_TEMPLATE: &str = "The program stopped because {count} background {taskWord} can never continue. `entrypoint` has finished, and every background task still running is waiting on a channel that nothing left in the program can use.";
const WHAT_INSTEAD_TEMPLATE: &str = "Make something send the value a waiting task needs, or call `.close()` on its channel before `entrypoint` returns so `.receive()` gives `none` and the task ends. A task waiting to send needs someone to receive from its full channel, or more room in the channel. If a task should not outlive `entrypoint`, keep its handle (`let handle = background {exampleTask}()`): `entrypoint` lets go of its handles when it returns, which stops their tasks.";
const WHY_TEMPLATE: &str = "The program waits for every background task without a handle to finish, and none of these tasks can finish, so the program would wait forever.";

const UNNAMED_TASK_EXAMPLE: &str = "worker";

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(crate) enum WaitKind {
    Receive,
    Send,
}

#[derive(Debug)]
pub(crate) struct StuckTask {
    pub(crate) name: Option<String>,
    pub(crate) waiting_for: WaitKind,
}

#[derive(Debug)]
pub(crate) struct StuckReport {
    pub(crate) tasks: Vec<StuckTask>,
}

impl WaitKind {
    fn phrase(self) -> &'static str {
        match self {
            WaitKind::Receive => "waiting to receive a value",
            WaitKind::Send => "waiting to send a value to a full channel",
        }
    }
}

impl StuckReport {
    pub(crate) fn teaching_message(&self) -> String {
        let count = self.tasks.len();
        let task_word = if count == 1 { "task" } else { "tasks" };
        let example_task = self
            .tasks
            .iter()
            .find_map(|task| task.name.as_deref())
            .unwrap_or(UNNAMED_TASK_EXAMPLE);
        let what = WHAT_TEMPLATE
            .replace("{count}", &count.to_string())
            .replace("{taskWord}", task_word);
        let what_instead = WHAT_INSTEAD_TEMPLATE.replace("{exampleTask}", example_task);
        let task_lines: String = self
            .task_lines()
            .iter()
            .map(|line| format!("    {line}\n"))
            .collect();
        format!("RUNTIME ERROR: {what}\n\n{task_lines}\n  {what_instead}\n\n  Why: {WHY_TEMPLATE}")
    }

    pub(crate) fn task_lines(&self) -> Vec<String> {
        let mut groups: BTreeMap<(Option<&str>, WaitKind), usize> = BTreeMap::new();
        for task in &self.tasks {
            *groups
                .entry((task.name.as_deref(), task.waiting_for))
                .or_default() += 1;
        }
        groups
            .into_iter()
            .map(|((name, waiting_for), how_many)| {
                let subject = match name {
                    Some(name) => format!("`{name}`"),
                    None => "a background task".to_owned(),
                };
                if how_many == 1 {
                    format!("{subject} is {}", waiting_for.phrase())
                } else {
                    format!("{subject}: {how_many} tasks, each {}", waiting_for.phrase())
                }
            })
            .collect()
    }
}

pub(crate) fn stop_program_with(report: &StuckReport) -> ! {
    crate::task_failure::flush_stdout();
    eprintln!("{}", report.teaching_message());
    std::process::exit(1);
}

#[cfg(test)]
mod tests {
    use super::*;

    const REGISTRY_TEXT: &str = include_str!("../../../registry/features.toml");

    fn registry_entry_field(field: &str) -> String {
        let entry_start = REGISTRY_TEXT
            .find("kind_name = \"StuckBackgroundTasksAtExit\"")
            .expect("registry/features.toml holds the StuckBackgroundTasksAtExit template");
        let entry = &REGISTRY_TEXT[entry_start..];
        let line = entry
            .lines()
            .find(|line| line.starts_with(&format!("{field} = \"")))
            .unwrap_or_else(|| panic!("the template has a {field}"));
        let quoted = line.split_once(" = ").expect("a key and a value").1;
        quoted
            .strip_prefix('"')
            .and_then(|rest| rest.strip_suffix('"'))
            .expect("a quoted value")
            .to_owned()
    }

    #[test]
    fn medium_runtime_text_drifts_from_the_registry_template() {
        assert_eq!(WHAT_TEMPLATE, registry_entry_field("what_template"));
        assert_eq!(
            WHAT_INSTEAD_TEMPLATE,
            registry_entry_field("what_instead_template")
        );
        assert_eq!(WHY_TEMPLATE, registry_entry_field("why_template"));
    }
}
