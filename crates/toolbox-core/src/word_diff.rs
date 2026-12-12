//! Diferença por palavras: o "Ver diferenças" do Estúdio e a prévia antes de substituir.

use std::time::{Duration, Instant};

/// Pedaços do "Ver diferenças": texto igual, inserido ou removido, por palavras.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Piece {
    Same(String),
    Added(String),
    Removed(String),
}

/// Quebra em palavras e espaços, mantendo tudo (juntar os pedaços devolve o texto).
fn tokens(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut last_space: Option<bool> = None;
    for (i, c) in s.char_indices() {
        let space = c.is_whitespace();
        if last_space.is_some_and(|l| l != space) {
            out.push(&s[start..i]);
            start = i;
        }
        last_space = Some(space);
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

/// Diferença por palavras entre dois textos, com prazo (texto enorme não trava).
pub fn word_diff(old: &str, new: &str) -> Vec<Piece> {
    let a = tokens(old);
    let b = tokens(new);
    let deadline = Instant::now() + Duration::from_millis(300);
    let ops =
        similar::capture_diff_slices_deadline(similar::Algorithm::Myers, &a, &b, Some(deadline));
    let mut out: Vec<Piece> = Vec::new();
    let mut push = |piece: Piece| match (out.last_mut(), piece) {
        (Some(Piece::Same(s)), Piece::Same(t))
        | (Some(Piece::Added(s)), Piece::Added(t))
        | (Some(Piece::Removed(s)), Piece::Removed(t)) => s.push_str(&t),
        (_, piece) => out.push(piece),
    };
    for op in ops {
        match op {
            similar::DiffOp::Equal { new_index, len, .. } => {
                push(Piece::Same(b[new_index..new_index + len].concat()));
            }
            similar::DiffOp::Delete {
                old_index, old_len, ..
            } => push(Piece::Removed(a[old_index..old_index + old_len].concat())),
            similar::DiffOp::Insert {
                new_index, new_len, ..
            } => push(Piece::Added(b[new_index..new_index + new_len].concat())),
            similar::DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => {
                push(Piece::Removed(a[old_index..old_index + old_len].concat()));
                push(Piece::Added(b[new_index..new_index + new_len].concat()));
            }
        }
    }
    out
}

/// Quais caracteres que não são espaço mudaram: os do texto antigo e os do novo, na ordem.
/// Serve a quem quebra as linhas do próprio jeito (a quebra não muda esses caracteres).
pub fn changed_chars(old: &str, new: &str) -> (Vec<bool>, Vec<bool>) {
    let (mut before, mut after) = (Vec::new(), Vec::new());
    for piece in word_diff(old, new) {
        let count = |text: &str| text.chars().filter(|c| !c.is_whitespace()).count();
        match piece {
            Piece::Same(t) => {
                before.resize(before.len() + count(&t), false);
                after.resize(after.len() + count(&t), false);
            }
            Piece::Removed(t) => before.resize(before.len() + count(&t), true),
            Piece::Added(t) => after.resize(after.len() + count(&t), true),
        }
    }
    (before, after)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_chars_follow_non_space_characters_on_both_sides() {
        let (old, new) = changed_chars("o gato\n preto", "o gato branco e");
        let marked = |text: &str, flags: &[bool]| -> String {
            let chars = text.chars().filter(|c| !c.is_whitespace());
            assert_eq!(chars.clone().count(), flags.len());
            chars
                .zip(flags)
                .filter(|(_, f)| **f)
                .map(|(c, _)| c)
                .collect()
        };
        assert_eq!(marked("o gato preto", &old), "preto");
        assert_eq!(marked("o gato branco e", &new), "brancoe");
    }

    #[test]
    fn changed_chars_are_all_false_for_equal_texts() {
        let (old, new) = changed_chars("a b", "a b");
        assert_eq!((old, new), (vec![false; 2], vec![false; 2]));
    }
}
