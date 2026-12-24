//! Order texts by how well their words match a question (BM25). No model, so the same input gives the same order.

use std::collections::{HashMap, HashSet};

/// Words that say nothing about the subject, in English, Spanish, Portuguese and German.
const FILLER: &str = " a an and are as at be by do doe did for from how in is it of on or that the thi to was what when where which who why will with \
    al como con cual de del el en es la las lo los para por que se su un una y \
    ao com da das do dos e em na no nos o os ou qual quando quanto uma \
    das dem den der des die ein eine für im ist mit oder und von wann was welche wie wo zu ";

/// The words of a question that matter; all of them when nothing else is left.
fn asked(question: &str) -> HashSet<String> {
    let all: HashSet<String> = words(question).into_iter().collect();
    let kept: HashSet<String> = all.iter().filter(|w| !FILLER.contains(&format!(" {w} "))).cloned().collect();
    if kept.is_empty() { all } else { kept }
}

pub fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| {
            let w = w.to_lowercase();
            // "invoices" should match "invoice".
            match w.strip_suffix('s') {
                Some(stem) if stem.chars().count() > 2 && !stem.ends_with('s') => stem.to_string(),
                _ => w,
            }
        })
        .collect()
}

/// One score per text; higher is better, 0 means no word in common.
pub fn scores(question: &str, texts: &[String]) -> Vec<f64> {
    let counts: Vec<(HashMap<String, f64>, f64)> = texts
        .iter()
        .map(|text| {
            let all = words(text);
            let length = all.len() as f64;
            let mut count = HashMap::new();
            all.into_iter().for_each(|w| *count.entry(w).or_insert(0.0) += 1.0);
            (count, length)
        })
        .collect();
    let total = texts.len() as f64;
    let average = (counts.iter().map(|c| c.1).sum::<f64>() / total.max(1.0)).max(1.0);
    let mut result = vec![0.0; texts.len()];
    for word in asked(question) {
        let having = counts.iter().filter(|c| c.0.contains_key(&word)).count() as f64;
        let rare = (1.0 + (total - having + 0.5) / (having + 0.5)).ln();
        for (score, (count, length)) in result.iter_mut().zip(&counts) {
            if let Some(n) = count.get(&word) {
                *score += rare * n * 2.2 / (n + 1.2 * (0.25 + 0.75 * length / average));
            }
        }
    }
    result
}

/// How many of the question's words the text has, from 0 to 1.
pub fn coverage(question: &str, text: &str) -> f64 {
    let (asked, has): (HashSet<_>, HashSet<_>) = (asked(question), words(text).into_iter().collect());
    if asked.is_empty() { 0.0 } else { asked.intersection(&has).count() as f64 / asked.len() as f64 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rare_words_decide_and_unrelated_texts_get_nothing() {
        let texts = ["the fee is the rule of the land", "late payment fee: 60 days", "bananas"].map(String::from);
        let s = scores("What is the late fees limit?", &texts);
        assert!(s[1] > s[0] && s[0] > 0.0 && s[2] == 0.0, "{s:?}");
        assert!(scores("x", &[]).is_empty());
    }

    #[test]
    fn coverage_counts_words_of_the_question() {
        assert_eq!(coverage("Brazil MEI limit", "Brazil is a country"), 1.0 / 3.0);
        assert_eq!(coverage("invoices", "one invoice"), 1.0);
        assert_eq!(coverage("", "x"), 0.0);
    }
}
