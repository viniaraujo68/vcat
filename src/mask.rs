use std::sync::LazyLock;

use regex::Regex;

const SAMPLE_VALUES: usize = 200;
const VISIBLE_TAIL: usize = 2;
const SENSITIVE_WORDS: [&str; 26] = [
    "cpf",
    "cnpj",
    "rg",
    "email",
    "mail",
    "nome",
    "name",
    "telefone",
    "celular",
    "fone",
    "phone",
    "endereco",
    "endereço",
    "logradouro",
    "address",
    "cep",
    "nascimento",
    "birth",
    "birthdate",
    "mae",
    "mãe",
    "mother",
    "documento",
    "document",
    "senha",
    "password",
];
const SENSITIVE_FRAGMENTS: [&str; 5] = ["cpf", "cnpj", "email", "phone", "telefone"];

static EMAIL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[^@\s]+@[^@\s]+\.[^@\s]+$").expect("valid regex"));

pub fn mask(value: &str) -> String {
    if EMAIL.is_match(value.trim())
        && let Some((user, domain)) = value.trim().split_once('@')
    {
        let first: String = user.chars().take(1).collect();
        return format!("{first}***@{domain}");
    }
    let total = value.chars().filter(|c| c.is_alphanumeric()).count();
    let hidden = if total > VISIBLE_TAIL * 2 {
        total - VISIBLE_TAIL
    } else {
        total
    };
    let mut seen = 0;
    value
        .chars()
        .map(|character| {
            if !character.is_alphanumeric() {
                return character;
            }
            seen += 1;
            if seen <= hidden { '*' } else { character }
        })
        .collect()
}

pub fn looks_sensitive<'a>(name: &str, values: impl Iterator<Item = &'a str>) -> bool {
    let name = name.to_lowercase();
    if name
        .split(|character: char| !character.is_alphanumeric())
        .any(|word| SENSITIVE_WORDS.contains(&word))
        || SENSITIVE_FRAGMENTS
            .iter()
            .any(|fragment| name.contains(fragment))
    {
        return true;
    }
    let sample: Vec<&str> = values
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .take(SAMPLE_VALUES)
        .collect();
    let sensitive = sample
        .iter()
        .filter(|value| EMAIL.is_match(value) || is_tax_id(value))
        .count();
    !sample.is_empty() && sensitive * 5 >= sample.len() * 4
}

fn is_tax_id(value: &str) -> bool {
    if value
        .chars()
        .any(|character| !character.is_ascii_digit() && !matches!(character, '.' | '-' | '/'))
    {
        return false;
    }
    let digits: Vec<u32> = value.chars().filter_map(|c| c.to_digit(10)).collect();
    if digits.iter().all(|&digit| digit == digits[0]) {
        return false;
    }
    match digits.len() {
        11 => {
            check_digit(&digits[..9], &[10, 9, 8, 7, 6, 5, 4, 3, 2]) == digits[9]
                && check_digit(&digits[..10], &[11, 10, 9, 8, 7, 6, 5, 4, 3, 2]) == digits[10]
        }
        14 => {
            check_digit(&digits[..12], &[5, 4, 3, 2, 9, 8, 7, 6, 5, 4, 3, 2]) == digits[12]
                && check_digit(&digits[..13], &[6, 5, 4, 3, 2, 9, 8, 7, 6, 5, 4, 3, 2])
                    == digits[13]
        }
        _ => false,
    }
}

fn check_digit(digits: &[u32], weights: &[u32]) -> u32 {
    let sum: u32 = digits.iter().zip(weights).map(|(d, w)| d * w).sum();
    match sum % 11 {
        0 | 1 => 0,
        remainder => 11 - remainder,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mask_keeps_the_shape_and_the_last_characters() {
        assert_eq!(mask("529.982.247-25"), "***.***.***-25");
        assert_eq!(mask("João da Silva"), "**** ** ***va");
        assert_eq!(mask("abcd"), "****");
        assert_eq!(mask(""), "");
    }

    #[test]
    fn mask_keeps_the_email_domain() {
        assert_eq!(mask("ana.souza@example.com"), "a***@example.com");
    }

    #[test]
    fn column_names_mark_sensitive_columns() {
        let none = || std::iter::empty::<&str>();
        assert!(looks_sensitive("CPF", none()));
        assert!(looks_sensitive("customer_name", none()));
        assert!(looks_sensitive("nr_cpf_cnpj", none()));
        assert!(looks_sensitive("EmailAddress", none()));
        assert!(!looks_sensitive("filename_count", ["a", "b"].into_iter()));
        assert!(!looks_sensitive("amount", ["10", "20"].into_iter()));
    }

    #[test]
    fn column_values_mark_sensitive_columns() {
        let tax_ids = ["529.982.247-25", "52998224725", "11.222.333/0001-81"];
        assert!(looks_sensitive("id", tax_ids.into_iter()));
        assert!(looks_sensitive(
            "contact",
            ["a@b.com", "c@d.org"].into_iter()
        ));
        let serials = ["12345678901", "11111111111", "98765432100"];
        assert!(!looks_sensitive("serial", serials.into_iter()));
    }
}
