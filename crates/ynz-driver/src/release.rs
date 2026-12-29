pub struct DevOnlyFlags {
    pub reveal_sensitive: bool,
    pub emit_ir: bool,
    pub no_optimize: bool,
    pub no_auto_parallel: bool,
}

struct Refusal {
    flag: &'static str,
    what_instead: &'static str,
    why: &'static str,
}

const REVEAL_SENSITIVE_REFUSAL: Refusal = Refusal {
    flag: "--reveal-sensitive",
    what_instead: "Remove `--reveal-sensitive` to make the release program, or remove `--release` when you want to see sensitive values while you are working on the program.",
    why: "A release program is the one you give to other people. `--reveal-sensitive` makes a program print passwords and other secrets that Yinz normally hides, so a release program never offers it.",
};

const EMIT_IR_REFUSAL: Refusal = Refusal {
    flag: "--emit-ir",
    what_instead: "Remove `--emit-ir` to make the release program, or remove `--release` when you want the extra file that shows the low-level steps the compiler made from your code.",
    why: "That file is only useful while you are working on the program. A release build produces just the program that your users need.",
};

const NO_OPTIMIZE_REFUSAL: Refusal = Refusal {
    flag: "--no-optimize",
    what_instead: "Remove `--no-optimize` to make the release program, or remove `--release` when you want builds that finish sooner while you are editing and re-running.",
    why: "`--no-optimize` skips the speed-ups the compiler normally adds, and a release program is meant to run as fast as it can for the people who use it.",
};

const NO_AUTO_PARALLEL_REFUSAL: Refusal = Refusal {
    flag: "--no-auto-parallel",
    what_instead: "Remove `--no-auto-parallel` to make the release program, or remove `--release` when you need your program to do its steps strictly one after the other.",
    why: "`--no-auto-parallel` stops Yinz from doing independent steps at the same time. It is a switch for checking the compiler, and a release program is meant to run as fast as it can.",
};

pub fn refusals_for_release(flags: &DevOnlyFlags) -> Vec<String> {
    [
        (flags.reveal_sensitive, REVEAL_SENSITIVE_REFUSAL),
        (flags.emit_ir, EMIT_IR_REFUSAL),
        (flags.no_optimize, NO_OPTIMIZE_REFUSAL),
        (flags.no_auto_parallel, NO_AUTO_PARALLEL_REFUSAL),
    ]
    .into_iter()
    .filter(|(passed, _)| *passed)
    .map(|(_, refusal)| {
        format!(
            "error: `{flag}` cannot be used together with `--release`.\n  What to do instead: {what_instead}\n  Why: {why}\n",
            flag = refusal.flag,
            what_instead = refusal.what_instead,
            why = refusal.why,
        )
    })
    .collect()
}

pub fn extra_link_arguments(release: bool) -> &'static [&'static str] {
    if release {
        &["-Wl,--gc-sections", "-Wl,-s"]
    } else {
        &[]
    }
}
