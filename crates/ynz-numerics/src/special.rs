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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ClassOrder {
    Unordered,
    Decided(std::cmp::Ordering),
    ByMagnitude { negative: bool },
}

pub(crate) fn order_by_class(left: Class, right: Class) -> ClassOrder {
    if left == Class::NotANumber || right == Class::NotANumber {
        return ClassOrder::Unordered;
    }
    let left_rank = order_rank(left);
    let right_rank = order_rank(right);
    if left_rank != right_rank {
        return ClassOrder::Decided(left_rank.cmp(&right_rank));
    }
    match left_rank {
        -1 => ClassOrder::ByMagnitude { negative: true },
        1 => ClassOrder::ByMagnitude { negative: false },
        _ => ClassOrder::Decided(std::cmp::Ordering::Equal),
    }
}

fn order_rank(class: Class) -> i8 {
    match class {
        Class::NotANumber | Class::Zero { .. } => 0,
        Class::Infinity { negative: true } => -2,
        Class::Infinity { negative: false } => 2,
        Class::Finite { negative: true } => -1,
        Class::Finite { negative: false } => 1,
    }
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
    fn order(left: Class, right: Class) -> ClassOrder {
        order_by_class(left, right)
    }

    const QUIET_NAN: Option<SpecialResult> = Some(SpecialResult::NotANumber);

    special_result_cases! {
        high_nan_propagates_through_add: Add, NAN, FINITE => QUIET_NAN;
        high_opposite_infinities_added_are_nan: Add, POSITIVE_INFINITY, NEGATIVE_INFINITY => QUIET_NAN;
        high_same_infinities_added_keep_their_sign: Add, NEGATIVE_INFINITY, NEGATIVE_INFINITY
            => Some(SpecialResult::Infinity { negative: true });
        high_infinity_added_to_finite_is_that_infinity: Add, FINITE, NEGATIVE_INFINITY
            => Some(SpecialResult::Infinity { negative: true });
        high_finite_added_to_finite_is_not_special: Add, FINITE, NEGATIVE_FINITE => None;
        high_infinity_times_zero_is_nan: Multiply, ZERO, POSITIVE_INFINITY => QUIET_NAN;
        high_infinity_times_negative_finite_is_negative_infinity: Multiply, POSITIVE_INFINITY, NEGATIVE_FINITE
            => Some(SpecialResult::Infinity { negative: true });
        high_infinity_divided_by_infinity_is_nan: Divide, POSITIVE_INFINITY, NEGATIVE_INFINITY => QUIET_NAN;
        high_zero_divided_by_zero_is_nan: Divide, ZERO, ZERO => QUIET_NAN;
        high_finite_divided_by_zero_is_infinity_with_the_product_sign: Divide, NEGATIVE_FINITE, ZERO
            => Some(SpecialResult::Infinity { negative: true });
        high_infinity_divided_by_finite_is_infinity: Divide, NEGATIVE_INFINITY, NEGATIVE_FINITE
            => Some(SpecialResult::Infinity { negative: false });
        high_finite_divided_by_infinity_is_left_to_the_caller: Divide, FINITE, POSITIVE_INFINITY => None;
        high_zero_divided_by_finite_is_left_to_the_caller: Divide, ZERO, FINITE => None;
    }

    #[test]
    fn high_nan_is_unordered_against_everything() {
        assert_eq!(order(NAN, FINITE), ClassOrder::Unordered);
        assert_eq!(order(ZERO, NAN), ClassOrder::Unordered);
    }

    #[test]
    fn high_zeros_of_either_sign_are_equal() {
        let negative_zero = Class::Zero { negative: true };
        assert_eq!(
            order(ZERO, negative_zero),
            ClassOrder::Decided(std::cmp::Ordering::Equal)
        );
    }

    #[test]
    fn high_infinities_bracket_every_finite_value_and_zero() {
        use std::cmp::Ordering::{Greater, Less};
        assert_eq!(
            order(NEGATIVE_INFINITY, NEGATIVE_FINITE),
            ClassOrder::Decided(Less)
        );
        assert_eq!(
            order(POSITIVE_INFINITY, FINITE),
            ClassOrder::Decided(Greater)
        );
        assert_eq!(order(NEGATIVE_FINITE, ZERO), ClassOrder::Decided(Less));
    }

    #[test]
    fn high_same_sign_finite_values_are_left_to_the_magnitude_compare() {
        assert_eq!(
            order(NEGATIVE_FINITE, NEGATIVE_FINITE),
            ClassOrder::ByMagnitude { negative: true }
        );
        assert_eq!(
            order(FINITE, FINITE),
            ClassOrder::ByMagnitude { negative: false }
        );
    }
}
