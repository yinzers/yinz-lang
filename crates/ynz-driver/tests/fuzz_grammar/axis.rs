#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Axis {
    Baseline,
    FailingMember,
    GroupInLoop,
    LongRunningMember,
}

pub const AXIS_PERIOD: u64 = 8;

impl Axis {
    pub const WIDENED: [Axis; 3] = [
        Axis::FailingMember,
        Axis::GroupInLoop,
        Axis::LongRunningMember,
    ];

    pub fn for_seed(seed: u64) -> Axis {
        match seed % AXIS_PERIOD {
            0 => Axis::FailingMember,
            1 => Axis::GroupInLoop,
            2 => Axis::LongRunningMember,
            _ => Axis::Baseline,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Axis::Baseline => "baseline",
            Axis::FailingMember => "failing-member",
            Axis::GroupInLoop => "group-in-loop",
            Axis::LongRunningMember => "long-running-member",
        }
    }
}
