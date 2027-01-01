#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Class {
    NotANumber,
    Infinity { negative: bool },
    Zero { negative: bool },
    Finite { negative: bool },
}

impl Class {
    fn negative(self) -> bool {
        match self {
            Class::NotANumber => false,
            Class::Infinity { negative }
            | Class::Zero { negative }
            | Class::Finite { negative } => negative,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Operation {
    Add,
    Multiply,
    Divide,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SpecialResult {
    NotANumber,
    Infinity { negative: bool },
}

pub(crate) fn special_result(
    operation: Operation,
    left: Class,
    right: Class,
) -> Option<SpecialResult> {
    use Class::{Infinity, NotANumber, Zero};
    if left == NotANumber || right == NotANumber {
        return Some(SpecialResult::NotANumber);
    }
    let quotient_or_product_sign = left.negative() ^ right.negative();
    match operation {
        Operation::Add => match (left, right) {
            (
                Infinity {
                    negative: left_negative,
                },
                Infinity {
                    negative: right_negative,
                },
            ) => {
                if left_negative == right_negative {
                    Some(SpecialResult::Infinity {
                        negative: left_negative,
                    })
                } else {
                    Some(SpecialResult::NotANumber)
                }
            }
            (Infinity { negative }, _) | (_, Infinity { negative }) => {
                Some(SpecialResult::Infinity { negative })
            }
            _ => None,
        },
        Operation::Multiply => match (left, right) {
            (Infinity { .. }, Zero { .. }) | (Zero { .. }, Infinity { .. }) => {
                Some(SpecialResult::NotANumber)
            }
            (Infinity { .. }, _) | (_, Infinity { .. }) => Some(SpecialResult::Infinity {
                negative: quotient_or_product_sign,
            }),
            _ => None,
        },
        Operation::Divide => match (left, right) {
            (Infinity { .. }, Infinity { .. }) | (Zero { .. }, Zero { .. }) => {
                Some(SpecialResult::NotANumber)
            }
            (Infinity { .. }, _) | (_, Zero { .. }) => Some(SpecialResult::Infinity {
                negative: quotient_or_product_sign,
            }),
            _ => None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    macro_rules! special_result_cases {
        ($($case:ident: $operation:ident, $left:expr, $right:expr => $expected:expr;)+) => {
            $(
                // bug: a special operand (NaN, infinity, zero) gives the wrong IEEE 754 result for both decimal128 and decimal_n | tier: High
                #[test]
                fn $case() {
                    assert_eq!(special_result(Operation::$operation, $left, $right), $expected);
                }
            )+
        };
    }

    const NAN: Class = Class::NotANumber;
    const POSITIVE_INFINITY: Class = Class::Infinity { negative: false };
    const NEGATIVE_INFINITY: Class = Class::Infinity { negative: true };
    const ZERO: Class = Class::Zero { negative: false };
    const NEGATIVE_FINITE: Class = Class::Finite { negative: true };
    const FINITE: Class = Class::Finite { negative: false };
    const QUIET_NAN: Option<SpecialResult> = Some(SpecialResult::NotANumber);

    special_result_cases! {
        nan_propagates_through_add: Add, NAN, FINITE => QUIET_NAN;
        opposite_infinities_added_are_nan: Add, POSITIVE_INFINITY, NEGATIVE_INFINITY => QUIET_NAN;
        same_infinities_added_keep_their_sign: Add, NEGATIVE_INFINITY, NEGATIVE_INFINITY
            => Some(SpecialResult::Infinity { negative: true });
        infinity_added_to_finite_is_that_infinity: Add, FINITE, NEGATIVE_INFINITY
            => Some(SpecialResult::Infinity { negative: true });
        finite_added_to_finite_is_not_special: Add, FINITE, NEGATIVE_FINITE => None;
        infinity_times_zero_is_nan: Multiply, ZERO, POSITIVE_INFINITY => QUIET_NAN;
        infinity_times_negative_finite_is_negative_infinity: Multiply, POSITIVE_INFINITY, NEGATIVE_FINITE
            => Some(SpecialResult::Infinity { negative: true });
        infinity_divided_by_infinity_is_nan: Divide, POSITIVE_INFINITY, NEGATIVE_INFINITY => QUIET_NAN;
        zero_divided_by_zero_is_nan: Divide, ZERO, ZERO => QUIET_NAN;
        finite_divided_by_zero_is_infinity_with_the_product_sign: Divide, NEGATIVE_FINITE, ZERO
            => Some(SpecialResult::Infinity { negative: true });
        infinity_divided_by_finite_is_infinity: Divide, NEGATIVE_INFINITY, NEGATIVE_FINITE
            => Some(SpecialResult::Infinity { negative: false });
        finite_divided_by_infinity_is_left_to_the_caller: Divide, FINITE, POSITIVE_INFINITY => None;
        zero_divided_by_finite_is_left_to_the_caller: Divide, ZERO, FINITE => None;
    }
}
