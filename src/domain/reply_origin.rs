//! **返答を何で作ったかのうち、利用者が書いた値から拾うもの**
//! （[ADR-0070](../../docs/adr/0070-each-reply-remembers-what-made-it.md) §決定2・3 / 作業単位 A-28 =
//! marukei/personacore#98）。**純粋関数。**
//!
//! # 全部を写さず、決めた引数だけを拾う（§決定3）
//!
//! 上流プロファイルの `args` は利用者が自由に書く欄で、鍵や個人のパスを含みうる。
//! **拾うのは [`ADAPTER_ARGS`] の5つだけ**で、ファイルを指す値はファイル名だけを残す（`/` と `\` のどちらの区切りでも）。
//! 強さの数（`FNAME:SCALE` の `SCALE`・層の範囲の数）はそのまま残す。**数として読めないものは残さない:**
//!
//! * `FNAME:SCALE` の `SCALE` が有限の数でなければ、**尾を捨てて**ファイル名だけを残す（`a.gguf:sk-x` は `a.gguf`）。
//!   **ドライブ文字の `:`**（1文字の英字・`:`・区切り —— `C:\…\x.gguf`）は強さの区切りと読まない。
//! * 層の範囲は、整数として読める値だけを残す。
//! * **ファイルの位置の値が `-` で始まるなら、別の引数とみなして値なしにする**（`--lora --api-key=sk-x` は値の無い `--lora`）。
//!   離れた形ではその語を次の引数として読み、`=` の形（`--lora=-x`）でも値を残さない。
//!
//! 値の綴りは、起こす llama.cpp（b13681 の `llama-server --help`）が受ける形に合わせてある:
//!
//! | 引数 | 値 |
//! |---|---|
//! | `--lora FNAME` | コンマ区切りで複数 |
//! | `--lora-scaled FNAME:SCALE,...` | コンマ区切りで複数 |
//! | `--control-vector FNAME` | コンマ区切りで複数 |
//! | `--control-vector-scaled FNAME:SCALE,...` | コンマ区切りで複数 |
//! | `--control-vector-layer-range START END` | 値が2つ |
//!
//! **`--lora=値` の形も同じに扱う**（§決定3）。値の無い末尾の引数は、値の無い1件として残す
//! （その引数が書かれていたことは調べる材料になる）。
//!
//! # ⚠ 守れないもの
//!
//! * **短い別名など、別の綴りは拾えない**（ADR-0070 §結果）。足りないと分かったら [`ADAPTER_ARGS`] に足す。
//! * **拾わない引数の値の数は知らない。** 拾わない引数が値として `--lora` という綴りを取る書き方
//!   （`--api-key --lora <秘密>`）では、`--lora` を拾い、`-` で始まらない次の語をファイル名として残す
//!   （ADR-0070 §結果）。llama.cpp はこの形を意図どおりに読まないので、起こせた面では起きないと見込む。
//! * **`--lora` と `--control-vector` には強さの位置が無いので、`:` の後ろもファイル名の一部として残る**
//!   （`--lora a.gguf:x` は `a.gguf:x` / ADR-0070 §結果）。
//! * **`-` で始まるかは、コンマで分ける前の値の先頭だけで見る**（`--lora a.gguf,-x` の `-x` は残る / §決定3）。
//! * **ディレクトリ名にコンマがあると、コンマで分けた断片がファイル名として残ることがある**（ADR-0070 §結果）。
//!   値はコンマで分けてから1つずつファイル名にするので、`C:\Users\a,b\x.gguf` は `C:\Users\a` と `b\x.gguf` に割れ、
//!   `a`（ディレクトリ名の前半）と `x.gguf` が残る。コンマの位置が分からないので、ディレクトリ名と見分けられない。

/// **拾う引数**（ADR-0070 §決定3）。**綴りはここ1か所。**
pub const ADAPTER_ARGS: [&str; 5] = [
    LORA,
    LORA_SCALED,
    CONTROL_VECTOR,
    CONTROL_VECTOR_SCALED,
    CONTROL_VECTOR_LAYER_RANGE,
];

const LORA: &str = "--lora";
const LORA_SCALED: &str = "--lora-scaled";
const CONTROL_VECTOR: &str = "--control-vector";
const CONTROL_VECTOR_SCALED: &str = "--control-vector-scaled";
const CONTROL_VECTOR_LAYER_RANGE: &str = "--control-vector-layer-range";

/// 拾った引数1つ。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterArg {
    /// 引数の綴り（[`ADAPTER_ARGS`] のどれか）。
    pub arg: &'static str,
    /// 残した値。ファイルはファイル名だけ、強さの数はそのまま（コンマ区切りの1つずつ・層の範囲の数1つずつ）。
    pub values: Vec<String>,
}

/// 値の読み方。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// `FNAME[,FNAME...]`。
    Files,
    /// `FNAME:SCALE[,FNAME:SCALE...]`。
    ScaledFiles,
    /// `START END`（値が2つ）。
    LayerRange,
}

/// 拾う引数なら、その綴りと値の読み方。**完全一致**（前方一致にしない）。
fn shape_of(arg: &str) -> Option<(&'static str, Shape)> {
    match arg {
        LORA => Some((LORA, Shape::Files)),
        LORA_SCALED => Some((LORA_SCALED, Shape::ScaledFiles)),
        CONTROL_VECTOR => Some((CONTROL_VECTOR, Shape::Files)),
        CONTROL_VECTOR_SCALED => Some((CONTROL_VECTOR_SCALED, Shape::ScaledFiles)),
        CONTROL_VECTOR_LAYER_RANGE => Some((CONTROL_VECTOR_LAYER_RANGE, Shape::LayerRange)),
        _ => None,
    }
}

/// **パスからファイル名だけを取る**（`/` と `\` のどちらの区切りでも）。区切りが無ければそのまま。
///
/// **`Path::file_name` を使わない**——Windows の外では `\` を区切りと読まないので、
/// `C:\Users\…\x.gguf` を書いたプロファイルを別の機で読むと、個人のパスが丸ごと残る。
#[must_use]
pub fn file_name_of(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// **`args` から [`ADAPTER_ARGS`] の5つだけを、書かれた順に拾う**（ADR-0070 §決定3）。
#[must_use]
pub fn adapter_args(args: &[String]) -> Vec<AdapterArg> {
    let mut picked = Vec::new();
    let mut at = 0;
    while at < args.len() {
        let raw = args[at].as_str();
        let (name, inline) = match raw.split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (raw, None),
        };
        at += 1;
        let Some((arg, shape)) = shape_of(name) else {
            continue;
        };
        let values = match shape {
            Shape::Files | Shape::ScaledFiles => {
                // **ファイルの位置の値が `-` で始まるなら、別の引数とみなす**（ADR-0070 §決定3）。
                // 離れた形では取らずに次の引数として読み、`=` の形では値を残さない。
                let value = inline.or_else(|| {
                    let next = args
                        .get(at)
                        .map(String::as_str)
                        .filter(|next| !next.starts_with('-'));
                    if next.is_some() {
                        at += 1;
                    }
                    next
                });
                value
                    .filter(|value| !value.starts_with('-'))
                    .map_or_else(Vec::new, |value| list_of(value, shape))
            }
            Shape::LayerRange => {
                let mut raw_values: Vec<&str> = inline.into_iter().collect();
                while raw_values.len() < 2 {
                    let Some(next) = args.get(at) else {
                        break;
                    };
                    raw_values.push(next);
                    at += 1;
                }
                raw_values
                    .into_iter()
                    .filter(|value| value.parse::<i64>().is_ok())
                    .map(str::to_owned)
                    .collect()
            }
        };
        picked.push(AdapterArg { arg, values });
    }
    picked
}

/// コンマ区切りの値を1つずつ読む。**空の項目は残さない。**
fn list_of(value: &str, shape: Shape) -> Vec<String> {
    value
        .split(',')
        .filter(|item| !item.is_empty())
        .map(|item| match shape {
            Shape::ScaledFiles => scaled_file(item),
            Shape::Files | Shape::LayerRange => file_name_of(item).to_owned(),
        })
        .collect()
}

/// `FNAME:SCALE` を `ファイル名:SCALE` にする（ADR-0070 §決定3）。
///
/// | 書かれた形 | 残すもの |
/// |---|---|
/// | `:` が無い | ファイル名だけ |
/// | 最後の `:` が**ドライブ文字**の `:`（`C:\…` / `c:/…` —— 1文字の英字・`:`・区切り） | ファイル名だけ |
/// | 最後の `:` の後ろが**有限の数** | `ファイル名:SCALE` |
/// | 最後の `:` の後ろが**それ以外**（鍵・`inf`・`NaN`・空） | **尾を捨てて**ファイル名だけ |
fn scaled_file(item: &str) -> String {
    match item.rsplit_once(':') {
        Some((file, tail)) if !is_drive(file, tail) => {
            let name = file_name_of(file);
            if tail.parse::<f64>().is_ok_and(f64::is_finite) {
                format!("{name}:{tail}")
            } else {
                name.to_owned()
            }
        }
        _ => file_name_of(item).to_owned(),
    }
}

/// `:` の前が1文字の英字で、後ろが区切りで始まる —— ドライブ文字の `:`（強さの区切りではない）。
fn is_drive(before: &str, after: &str) -> bool {
    let mut letters = before.chars();
    matches!((letters.next(), letters.next()), (Some(letter), None) if letter.is_ascii_alphabetic())
        && after.starts_with(['\\', '/'])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(raw: &[&str]) -> Vec<String> {
        raw.iter().map(|arg| (*arg).to_owned()).collect()
    }

    fn picked(arg: &'static str, values: &[&str]) -> AdapterArg {
        AdapterArg {
            arg,
            values: values.iter().map(|value| (*value).to_owned()).collect(),
        }
    }

    /// **ファイル名は `/` と `\` のどちらの区切りでも取れる。**
    #[test]
    fn the_file_name_is_taken_with_either_separator() {
        assert_eq!(
            file_name_of(r"C:\Users\someone\loras\style.gguf"),
            "style.gguf"
        );
        assert_eq!(file_name_of("/home/someone/loras/style.gguf"), "style.gguf");
        assert_eq!(file_name_of(r"D:\mixed/dir\style.gguf"), "style.gguf");
        assert_eq!(file_name_of("style.gguf"), "style.gguf");
        assert_eq!(file_name_of(""), "");
    }

    /// **5つの引数を書かれた順に拾い、他は拾わない。** 鍵・個人のパス・`--host` の類は1つも残らない。
    #[test]
    fn only_the_five_arguments_are_picked_and_paths_become_file_names() {
        let written = args(&[
            "--api-key",
            "sk-live-0123456789",
            "--lora",
            r"C:\Users\someone\loras\a.gguf",
            "--ctx-size",
            "8192",
            "--lora-scaled",
            "/home/someone/loras/b.gguf:0.5,/home/someone/loras/c.gguf:1.25",
            "--control-vector",
            r"C:\Users\someone\cv\d.gguf,e.gguf",
            "--control-vector-scaled",
            r"C:\Users\someone\cv\f.gguf:-0.8",
            "--control-vector-layer-range",
            "10",
            "20",
            "--mmproj",
            r"C:\Users\someone\mmproj.gguf",
        ]);
        assert_eq!(
            adapter_args(&written),
            vec![
                picked(LORA, &["a.gguf"]),
                picked(LORA_SCALED, &["b.gguf:0.5", "c.gguf:1.25"]),
                picked(CONTROL_VECTOR, &["d.gguf", "e.gguf"]),
                picked(CONTROL_VECTOR_SCALED, &["f.gguf:-0.8"]),
                picked(CONTROL_VECTOR_LAYER_RANGE, &["10", "20"]),
            ]
        );
        let all = format!("{:?}", adapter_args(&written));
        for secret in ["sk-live", "someone", "8192", "mmproj", "--api-key"] {
            assert!(!all.contains(secret), "{secret} が残った: {all}");
        }
    }

    /// **`--lora=値` の形も同じに扱う**（`=` の後ろが値）。強さの付いた形も。
    #[test]
    fn the_equals_form_is_read_like_the_separate_form() {
        let written = args(&[
            r"--lora=C:\Users\someone\loras\a.gguf",
            "--lora-scaled=/home/someone/b.gguf:0.5",
            "--control-vector-layer-range=3",
            "7",
            "--api-key=sk-live-0123456789",
        ]);
        assert_eq!(
            adapter_args(&written),
            vec![
                picked(LORA, &["a.gguf"]),
                picked(LORA_SCALED, &["b.gguf:0.5"]),
                picked(CONTROL_VECTOR_LAYER_RANGE, &["3", "7"]),
            ]
        );
    }

    /// **ドライブの `:` を強さの区切りと読まない。** ドライブ文字は「1文字の英字・`:`・区切り」の形だけ。
    #[test]
    fn a_drive_letter_is_not_read_as_a_scale() {
        let written = args(&[
            "--lora-scaled",
            r"C:\Users\someone\a.gguf,C:\Users\someone\b.gguf:0.75,d:/srv/e.gguf",
        ]);
        assert_eq!(
            adapter_args(&written),
            vec![picked(LORA_SCALED, &["a.gguf", "b.gguf:0.75", "e.gguf"])]
        );
    }

    /// **強さの位置にあるものが数として読めなければ、尾を捨ててファイル名だけを残す**（ADR-0070 §決定3）。
    /// 強さの位置には鍵を書けるので、数でないものは1文字も残さない。有限でない数も残さない。
    /// ドライブ文字に似た「1文字・`:`」でも、区切りが続かなければ強さの区切りと読む（`k:sk-x` の `sk-x` を残さない）。
    #[test]
    fn a_scale_that_is_not_a_number_is_dropped_with_its_tail() {
        let written = args(&[
            "--lora-scaled",
            r"a.gguf:sk-x,/srv/c.gguf:not-a-number,C:\Users\someone\d.gguf:sk-y,k:sk-z,e.gguf:inf,f.gguf:NaN,g.gguf:",
        ]);
        assert_eq!(
            adapter_args(&written),
            vec![picked(
                LORA_SCALED,
                &[
                    "a.gguf", "c.gguf", "d.gguf", "k", "e.gguf", "f.gguf", "g.gguf"
                ]
            )]
        );
        let all = format!("{:?}", adapter_args(&written));
        for secret in ["sk-", "not-a-number", "someone", "inf", "NaN"] {
            assert!(!all.contains(secret), "{secret} が残った: {all}");
        }
    }

    /// **ファイルの位置にある値が `-` で始まるなら、値の無い1件にする**（ADR-0070 §決定3）。
    /// 離れた形では、その語を次の引数として読む（拾う引数なら拾う）。`=` の形でも値を残さない。
    #[test]
    fn a_value_starting_with_a_dash_is_not_a_file() {
        assert_eq!(
            adapter_args(&args(&["--lora", "--api-key=sk-x"])),
            vec![picked(LORA, &[])]
        );
        assert_eq!(
            adapter_args(&args(&["--lora-scaled", "--api-key", "sk-x"])),
            vec![picked(LORA_SCALED, &[])]
        );
        assert_eq!(
            adapter_args(&args(&["--control-vector=-sk-x"])),
            vec![picked(CONTROL_VECTOR, &[])]
        );
        assert_eq!(
            adapter_args(&args(&["--lora", "--lora", "x.gguf"])),
            vec![picked(LORA, &[]), picked(LORA, &["x.gguf"])]
        );
        // 対照: `-` で始まらない値は、今までどおりファイルとして読む。
        assert_eq!(
            adapter_args(&args(&["--lora", "x-y.gguf"])),
            vec![picked(LORA, &["x-y.gguf"])]
        );
    }

    /// **値の無い末尾の引数は、値の無い1件として残す。** 層の範囲の値が1つしか無くても止まらない。
    #[test]
    fn a_trailing_argument_without_a_value_is_kept_without_values() {
        assert_eq!(adapter_args(&args(&["--lora"])), vec![picked(LORA, &[])]);
        assert_eq!(
            adapter_args(&args(&["--control-vector-layer-range", "4"])),
            vec![picked(CONTROL_VECTOR_LAYER_RANGE, &["4"])]
        );
        assert_eq!(
            adapter_args(&args(&["--ctx-size", "8192", "--lora-scaled"])),
            vec![picked(LORA_SCALED, &[])]
        );
    }

    /// **層の範囲は、整数として読めない値を残さない**（数でないものは鍵かもしれない）。
    #[test]
    fn a_layer_range_keeps_only_integers() {
        assert_eq!(
            adapter_args(&args(&[
                "--control-vector-layer-range",
                "sk-live-0123",
                "12"
            ])),
            vec![picked(CONTROL_VECTOR_LAYER_RANGE, &["12"])]
        );
    }

    /// **値として取った語は、次の引数として読まない**（llama.cpp と同じ読み方）。
    #[test]
    fn a_value_is_not_read_again_as_an_argument() {
        assert_eq!(
            adapter_args(&args(&[
                "--lora-scaled",
                "lora.gguf:0.5",
                "--lora",
                "x.gguf"
            ])),
            vec![
                picked(LORA_SCALED, &["lora.gguf:0.5"]),
                picked(LORA, &["x.gguf"])
            ]
        );
        assert_eq!(
            adapter_args(&args(&["--lora", "--control-vector"])),
            vec![picked(LORA, &[]), picked(CONTROL_VECTOR, &[])]
        );
    }

    /// **似た綴りは拾わない**（前方一致にしない）。
    #[test]
    fn similar_spellings_are_not_picked() {
        assert_eq!(
            adapter_args(&args(&[
                "--lora-init-without-apply",
                "--loraX",
                "x.gguf",
                "-lora",
                "y.gguf",
                "--LORA",
                "z.gguf",
            ])),
            Vec::new()
        );
    }

    /// **守れないもの: ディレクトリ名のコンマ**（モジュールの doc / ADR-0070 §結果）。
    /// 断片（ディレクトリ名の前半）が1つ残るが、それより前のパスは残らない。doc の例をそのまま固定する。
    #[test]
    fn a_comma_in_a_directory_leaves_one_fragment_of_it() {
        assert_eq!(
            adapter_args(&args(&["--lora", r"C:\Users\a,b\x.gguf"])),
            vec![picked(LORA, &["a", "x.gguf"])]
        );
    }

    /// **守れないもの: 強さの位置が無い引数の `:` の後ろと、コンマで分けた2つ目以降の `-`**
    /// （モジュールの doc / ADR-0070 §決定3・§結果）。doc の例をそのまま固定する。
    #[test]
    fn a_tail_after_a_colon_and_a_later_dash_stay_in_a_plain_file_list() {
        assert_eq!(
            adapter_args(&args(&["--lora", "a.gguf:x"])),
            vec![picked(LORA, &["a.gguf:x"])]
        );
        assert_eq!(
            adapter_args(&args(&["--lora", "a.gguf,-x"])),
            vec![picked(LORA, &["a.gguf", "-x"])]
        );
    }

    /// 空の `args`。
    #[test]
    fn no_arguments_pick_nothing() {
        assert_eq!(adapter_args(&[]), Vec::new());
    }
}
