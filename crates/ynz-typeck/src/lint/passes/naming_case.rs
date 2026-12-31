pub(super) fn starts_with_capital_letter(name: &str) -> bool {
    name.chars().next().is_some_and(char::is_uppercase)
}

pub(super) fn to_type_name(name: &str) -> String {
    let words: String = name
        .split('_')
        .filter(|word| !word.is_empty())
        .map(capitalize_first_letter)
        .collect();
    match words.chars().next() {
        Some(first) if first.is_alphabetic() => words,
        _ => format!("Type{words}"),
    }
}

pub(super) fn to_lowercase_name(name: &str) -> String {
    let mut words = name.split('_').filter(|word| !word.is_empty());
    let first_word = words.next().map(lowercase_leading_capitals);
    let Some(first_word) = first_word else {
        return name.to_string();
    };
    let mut joined = first_word;
    for word in words {
        joined.push_str(&capitalize_first_letter(&lowercase_leading_capitals(word)));
    }
    joined
}

fn capitalize_first_letter(word: &str) -> String {
    let mut characters = word.chars();
    match characters.next() {
        Some(first) => first.to_uppercase().chain(characters).collect(),
        None => String::new(),
    }
}

fn lowercase_leading_capitals(word: &str) -> String {
    let characters: Vec<char> = word.chars().collect();
    let capitals_in_a_row = characters
        .iter()
        .take_while(|character| character.is_uppercase())
        .count();
    let capitals_to_lower = if capitals_in_a_row == characters.len() {
        capitals_in_a_row
    } else {
        capitals_in_a_row.saturating_sub(1).max(1)
    };
    characters
        .iter()
        .enumerate()
        .map(|(position, character)| {
            if position < capitals_to_lower {
                character.to_lowercase().collect::<String>()
            } else {
                character.to_string()
            }
        })
        .collect()
}
