//! Text as people type it in a hurry: small letters without accents, so
//! "tai lieu" is "Tài liệu" and "dien thoai" is "Điện thoại".

/// A small Latin letter without its accents; any other sign as it is.
fn bare(c: char) -> char {
    match c {
        'à' | 'á' | 'ả' | 'ã' | 'ạ' | 'ă' | 'ằ' | 'ắ' | 'ẳ' | 'ẵ' | 'ặ' | 'â' | 'ầ' | 'ấ' | 'ẩ' | 'ẫ' | 'ậ' | 'ä' | 'å' | 'ā' | 'ą' => 'a',
        'è' | 'é' | 'ẻ' | 'ẽ' | 'ẹ' | 'ê' | 'ề' | 'ế' | 'ể' | 'ễ' | 'ệ' | 'ë' | 'ē' | 'ę' | 'ě' => 'e',
        'ì' | 'í' | 'ỉ' | 'ĩ' | 'ị' | 'î' | 'ï' | 'ī' => 'i',
        'ò' | 'ó' | 'ỏ' | 'õ' | 'ọ' | 'ô' | 'ồ' | 'ố' | 'ổ' | 'ỗ' | 'ộ' | 'ơ' | 'ờ' | 'ớ' | 'ở' | 'ỡ' | 'ợ' | 'ö' | 'ø' | 'ō' => 'o',
        'ù' | 'ú' | 'ủ' | 'ũ' | 'ụ' | 'ư' | 'ừ' | 'ứ' | 'ử' | 'ữ' | 'ự' | 'û' | 'ü' | 'ū' | 'ů' => 'u',
        'ỳ' | 'ý' | 'ỷ' | 'ỹ' | 'ỵ' | 'ÿ' => 'y',
        'đ' => 'd',
        'ç' | 'ć' | 'č' => 'c',
        'ñ' | 'ń' | 'ň' => 'n',
        'ş' | 'ś' | 'š' => 's',
        'ğ' => 'g',
        'ż' | 'ź' | 'ž' => 'z',
        'ł' => 'l',
        'ř' => 'r',
        _ => c,
    }
}

/// Adds `s`, folded, to `out`.
pub fn fold_into(s: &str, out: &mut String) {
    for c in s.chars() {
        if c.is_ascii() {
            out.push(c.to_ascii_lowercase());
        } else {
            // Accents that stand by themselves ("e" and U+0301) go.
            out.extend(c.to_lowercase().filter(|c| !('\u{300}'..='\u{36F}').contains(c)).map(bare));
        }
    }
}

pub fn fold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    fold_into(s, &mut out);
    out
}

/// Whether `word` starts with `typed` but for one slip: a letter wrong, left
/// out, too many, or two swapped. The first letter has to be right.
pub fn nearly_starts(word: &str, typed: &str) -> bool {
    let (w, t): (Vec<char>, Vec<char>) = (word.chars().collect(), typed.chars().collect());
    w.first() == t.first() && (t.len().saturating_sub(1)..=t.len() + 1).any(|n| n <= w.len() && one_slip(&w[..n], &t))
}

fn one_slip(a: &[char], b: &[char]) -> bool {
    let same = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let (x, y) = (&a[same..], &b[same..]);
    match (x.len(), y.len()) {
        (0, 0) => true,
        (m, n) if m == n => x[1..] == y[1..] || (m > 1 && x[0] == y[1] && x[1] == y[0] && x[2..] == y[2..]),
        (m, n) if m == n + 1 => x[1..] == *y,
        (m, n) if m + 1 == n => *x == y[1..],
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accents_and_capitals_go() {
        assert_eq!(fold("Điện Thoại ĐẸP"), "dien thoai dep");
        assert_eq!(fold("Nguyễn Trường Tộ, Hưởng ứng"), "nguyen truong to, huong ung");
        // As macOS writes names: the accents stand by themselves.
        assert_eq!(fold("Tài liệu"), fold("Ta\u{300}i lie\u{323}\u{302}u"));
        assert_eq!(fold("ক্যাল"), "ক্যাল");
    }

    #[test]
    fn one_slip_is_forgiven_and_two_are_not() {
        for typed in ["photoshop", "photshop", "phottoshop", "phtooshop", "photoshp", "phoroshop", "photp"] {
            assert!(nearly_starts("photoshop", typed), "{typed}");
        }
        for typed in ["hotoshop", "phtshop", "premiere"] {
            assert!(!nearly_starts("photoshop", typed), "{typed}");
        }
    }
}
