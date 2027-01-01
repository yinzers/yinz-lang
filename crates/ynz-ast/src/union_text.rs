pub const UNION_JOINER: &str = " or ";

pub fn join_union_variants<I, S>(variants: I) -> String
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut joined = String::new();
    for (position, variant) in variants.into_iter().enumerate() {
        if position > 0 {
            joined.push_str(UNION_JOINER);
        }
        joined.push_str(variant.as_ref());
    }
    joined
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn low_a_union_printed_with_a_pipe_on_one_surface_and_or_on_another() {
        assert_eq!(
            join_union_variants(["Circle", "Square"]),
            "Circle or Square"
        );
        assert_eq!(
            join_union_variants(vec![
                "Circle".to_string(),
                "Square".to_string(),
                "Triangle".to_string()
            ]),
            "Circle or Square or Triangle"
        );
        assert_eq!(join_union_variants(["Circle"]), "Circle");
    }
}
