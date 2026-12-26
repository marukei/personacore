//! **偽の `llama`**（[ADR-0042](../../docs/adr/0042-the-executable-owns-the-upstream-it-starts.md)
//! §見張り番 / 作業単位 F-4b-1）。
//!
//! # なぜ要るのか（CLAUDE.md §4）
//!
//! > **本物を起こせない経路は、偽物（何もしない同名の実行ファイルを `PATH` の先頭に置く）で
//! > 起こすこと。** 「走らせられないから走査だけ」は、その経路に見張り番が1本も無いのと同じ。
//!
//! **`F-9` はこれを守らず、実機で回帰を出した**（起こす経路が死に、`llama` が
//! GPU を 11.7 GB 掴んだまま残った）。**本物の `llama serve` は GPU を掴むので走らせない。**
//! **こちらは GPU も VRAM も1バイトも使わない。**
//!
//! # 受ける形は本物と同じ
//!
//! ```text
//! llama serve -m <gguf> --host <h> --port <p> [args…]
//! ```
//!
//! **`llama-server`（＋ `.exe`）という名前で置かれたときは、`serve` を付けない形を受ける**
//! （ADR-0069 §決定1 / 作業単位 A-27 = marukei/personacore#95）:
//!
//! ```text
//! llama-server -m <gguf> --host <h> --port <p> [args…]
//! ```
//!
//! **⚠ 名前で受ける形を変えるのは、渡っても通る偽物ではこの違いを見張れないから。**
//! 本物の `llama-server` は `serve` を知らない引数として断る。`llama` は `serve` が無いと
//! 待ち受けない。**この偽物もそれぞれ、待ち受けずに終わる**（終了コード [`WRONG_SHAPE_EXIT`]）。
//!
//! **`--pc-` で始まる引数だけが、この偽物の腕を選ぶ**（本物には無い綴り）。
//!
//! | 腕 | 何をするか |
//! |---|---|
//! | （既定） | 待ち受けて、`/v1/models` に **`-m` の綴りそのもの**を並べる |
//! | `--pc-answer <id>` | **別の名前**を名乗る（「載ったのは別のモデル」の腕） |
//! | `--pc-exit <code>` | **待ち受けずに即終了**（「子が自分で終了した」の腕） |
//! | `--pc-touch <path>` | 起きた印にそのファイルを作る。**中身は受け取った引数列そのもの**（**一度も呼ばれないこと**と、**`--host` / `--port` に何が渡ったか**を見る腕） |
//! | `--pc-ctx <N>` | `/v1/models` の `meta.n_ctx` に `N` を名乗る（**載ったら測り直す**ことを見る腕） |
//! | `--pc-exit-after <秒>` | 待ち受けたまま、その秒数で**自分で終了する**（実行ファイル経由の腕が `kill` しか送れないので、**生きた偽物に上限を付ける**） |
//! | `--pc-loading <秒>` | 起きてからその秒数のあいだ、**どの綴りにも 503 を返す**（「載せている最中」の腕 / 作業単位 B-51）。返すたびに標準出力へ `LOADING_LINE` を1行書く |
//! | `--pc-chat <本文>` | `/v1/chat/completions` に**その本文で答える**（ストリーミングでない形だけ / 作業単位 A-28）。無ければ 404 |
//! | `--pc-pid <path>` | 起きたらすぐ、**自分の PID と改行**をそのファイルに書く（作業単位 B-90 = marukei/personacore#105。テストが PID でこの偽物を見張り、後始末で止める。改行は書き終わりの印） |
//! | `--pc-grandchild <path>` | **最初の接続を受けたときに**、自分の写しを**孫**として1つ起こす。孫は `--pc-pid <path>` で PID を書き、待ち受けずに `--pc-grandchild-linger` の秒数（無ければ [`DEFAULT_LINGER_SECONDS`]）だけ居て終わる（作業単位 B-90。子が起こしたプロセスがジョブの外に出ることを見る腕） |
//! | `--pc-grandchild-linger <秒>` | 孫が居る秒数（`--pc-grandchild` と組で使う） |
//! | `--pc-linger <秒>` | **待ち受けずに**、その秒数だけ居て終わる（孫の腕が使う。置かれた名前と形の照合より先に効く） |
//!
//! **⚠ 孫を最初の接続で起こすのは、personacore が子をジョブに入れた後に起こすため**
//! （ADR-0072 §決定2）。起きた直後に起こすと、ジョブに入れる前に起こした孫は、
//! 設定に関係なくジョブの外に居る —— `JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK` を外す変異が観測できない。
//! **personacore が接続するのは、起こした関数が子をジョブに入れて返った後**（載るのを待つ番人）。
//!
//! **⚠ `--host` にワイルドカード（`0.0.0.0` / `::` 等）が1つでもあれば、待ち受けずに終わる**
//! （終了コード 97 / 作業単位 F-4b-2）。**変異検査で personacore の検証を外しても、
//! この機にワイルドカードの待ち受けは作られない。**
//!
//! # ⚠ `/api/v0/models` は 404 を返す
//!
//! **本物の `llama-server` がそうだから**（作業単位 G-2 が実測）。
//! personacore は1つ目で 404 を受けて `/v1/models` へ読み替える
//! （`llm::LmStudioClient::models`）——**その経路ごと通す。**
//!
//! # ⚠ この実行ファイルは配布物に入らない
//!
//! `Cargo.toml` の `required-features = ["testing"]` で、
//! **素の `cargo build` からは作られない。**

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;

/// 名乗る綴りを差し替える腕。
const ANSWER_FLAG: &str = "--pc-answer";
/// 即終了する腕。
const EXIT_FLAG: &str = "--pc-exit";
/// 起きた印を作る腕。
const TOUCH_FLAG: &str = "--pc-touch";
/// **窓（`meta.n_ctx`）を名乗る腕。**
///
/// **本物の `llama-server` は名乗る。** 名乗らないと、personacore は
/// **実効コンテキスト長を採れない**ので、予算が落とし所のまま動かない
/// ——それでは「載ったら採る」経路を一度も通らない。
const CTX_FLAG: &str = "--pc-ctx";
/// **しばらく答えてから、自分で終わる腕。**
///
/// **実行ファイルを起こすテストは、強制終了しかできない**ので、
/// **そのままだと偽物が孤児として残る**（`tests/upstream_cli.rs` の doc）。
/// **Windows ではジョブが止める**（ADR-0072）が、Windows 以外とジョブを使えないときのために、この上限は外さない。
/// **自分から終わる腕を用意しておけば、起こす経路を通しても残さずに済む。**
const EXIT_AFTER_FLAG: &str = "--pc-exit-after";
/// **載せている最中を演じる腕**（作業単位 B-51）。
///
/// **本物の `llama-server` は、待ち受けを開いてからモデルを読む。**
/// 読み終わるまでは**どの綴りにも** `503`（`Loading model`）を返す
/// ——`/api/v0/models` も `/v1/models` も。**両方の読み手が失敗する形**を作るのはこの腕だけ。
const LOADING_FLAG: &str = "--pc-loading";

/// **`/v1/chat/completions` に、この本文で答える**（ストリーミングでない形だけ / 作業単位 A-28）。
/// **無ければチャットは 404**（今までどおり）。起こした面の返答に出どころが残ることを見る腕が使う。
const CHAT_FLAG: &str = "--pc-chat";

/// **503 を返したたびに標準出力へ書く1行**（`upstream-logs/*.out.log` に落ちる）。
///
/// **見る側（`tests/upstream_launch.rs`）はこの綴りで「番人が本当に 503 を受けた」を確かめる**
/// ——書かれていなければ、「WARN が出ない」は 503 を一度も受けていないだけでも成立する。
const LOADING_LINE: &str = "fake llama: 載せている最中なので 503 を返しました";

/// **自分の PID を書く腕**（作業単位 B-90）。
const PID_FLAG: &str = "--pc-pid";

/// **最初の接続で孫を起こす腕**（作業単位 B-90）。値は孫が PID を書くファイル。
const GRANDCHILD_FLAG: &str = "--pc-grandchild";

/// **待ち受けずに居るだけの腕**（孫が使う / 作業単位 B-90）。
const LINGER_FLAG: &str = "--pc-linger";

/// **孫が居る秒数**（作業単位 B-90）。無ければ [`DEFAULT_LINGER_SECONDS`]。
const GRANDCHILD_LINGER_FLAG: &str = "--pc-grandchild-linger";

/// **孫が居る秒数の既定**（`--pc-grandchild-linger` が無いとき）。**生きた孫を残さないための上限。**
const DEFAULT_LINGER_SECONDS: u64 = 30;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();

    let value_of = |flag: &str| -> Option<String> {
        args.iter()
            .position(|arg| arg == flag)
            .and_then(|at| args.get(at + 1))
            .cloned()
    };

    // **起きた印は、いちばん先に付ける。** 即終了の腕でも残る。
    if let Some(path) = value_of(TOUCH_FLAG) {
        let _ = std::fs::write(&path, args.join(" "));
    }

    // **PID も先に書く**（作業単位 B-90）。見張る側は、この PID で開いた handle を持ち続ける。
    // **末尾に改行を付けて1回で書く。** 読む側は改行で終わった中身だけを読む（書きかけの数字を読まない）。
    if let Some(path) = value_of(PID_FLAG) {
        let _ = std::fs::write(&path, format!("{}\n", std::process::id()));
    }

    // **居るだけの腕（孫）は、形の照合より先に帰る**——孫は `serve` を受け取らない。
    if let Some(seconds) = value_of(LINGER_FLAG).and_then(|raw| raw.parse::<u64>().ok()) {
        std::thread::sleep(std::time::Duration::from_secs(seconds));
        std::process::exit(0);
    }

    // **置かれた名前と、受け取った形が合わなければ、待ち受けずに帰る**（作業単位 A-27）。
    // **印の後に見る**——どんな形を受け取ったかは、印に残す。
    if let Some(wrong) = wrong_shape(&own_name(), &args) {
        eprintln!("fake llama: {wrong}");
        std::process::exit(WRONG_SHAPE_EXIT);
    }

    // **即終了の腕は、待ち受けずに帰る**（`HasExited` の相当）。
    if let Some(code) = value_of(EXIT_FLAG) {
        eprintln!("fake llama: 即終了します（{code}）");
        std::process::exit(code.parse().unwrap_or(1));
    }

    // **ワイルドカードでは絶対に待ち受けない**（作業単位 F-4b-2 / Issue origin#2）。
    //
    // **この機にワイルドカードの待ち受けを作らない**——変異検査で personacore の検証を外すと、
    // **この偽物は `--host 0.0.0.0` を受け取りうる。** 検証が効いているかは
    // 「偽物が一度も呼ばれない（印が無い）」で見るので、**呼ばれたら待ち受けずに終わればよい。**
    // **`--host` は全部見る**（`=` で繋いだ形も）——下の `value_of` は最初の1つしか読まない。
    if let Some(wildcard) = wildcard_host(&args) {
        eprintln!("fake llama: ワイルドカード（{wildcard}）では待ち受けません");
        std::process::exit(WILDCARD_EXIT);
    }

    let host = value_of("--host").unwrap_or_else(|| "127.0.0.1".to_owned());
    let port = value_of("--port").unwrap_or_else(|| "0".to_owned());
    // **既定は `-m` の綴りそのもの。** 本物の `llama-server` は gguf の絶対パスを名乗る。
    let model = value_of(ANSWER_FLAG)
        .or_else(|| value_of("-m"))
        .unwrap_or_else(|| "unknown".to_owned());

    // **窓は起動時に1度だけ読む。** 応答のたびに読み直しても同じ答えになる。
    let context_length = value_of(CTX_FLAG);
    // **チャットに答えるときの本文**（`--pc-chat`。無ければチャットは 404 のまま）。
    let chat_reply = value_of(CHAT_FLAG);

    // **載せている最中の締め切り。起きた時点から数える**（待ち受けより前に決める）。
    let loading_until = value_of(LOADING_FLAG)
        .and_then(|raw| raw.parse::<u64>().ok())
        .map(|seconds| std::time::Instant::now() + std::time::Duration::from_secs(seconds));

    // **決められた秒数で自分を終わらせる**（`--pc-exit-after`）。
    // **待ち受けの `incoming()` は止まらない**ので、別のスレッドから丸ごと終える。
    if let Some(seconds) = value_of(EXIT_AFTER_FLAG).and_then(|raw| raw.parse::<u64>().ok()) {
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(seconds));
            eprintln!("fake llama: {seconds} 秒たったので終わります");
            std::process::exit(0);
        });
    }

    let listener = match TcpListener::bind(format!("{host}:{port}")) {
        Ok(listener) => listener,
        Err(err) => {
            eprintln!("fake llama: 待ち受けできません（{err}）");
            std::process::exit(2);
        }
    };
    println!("fake llama: {host}:{port} で待ち受けます（{model}）");

    // **孫を起こす腕は、最初の接続で1回だけ起こす**（モジュールの doc の ⚠）。
    let mut grandchild_pid_file = value_of(GRANDCHILD_FLAG);
    let linger_seconds = value_of(GRANDCHILD_LINGER_FLAG)
        .and_then(|raw| raw.parse::<u64>().ok())
        .unwrap_or(DEFAULT_LINGER_SECONDS);

    // **1本ずつ受ける。** 起動時の照会は直列なので、これで足りる。
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        if let Some(pid_file) = grandchild_pid_file.take() {
            spawn_grandchild(&pid_file, linger_seconds);
        }
        let mut reader = BufReader::new(match stream.try_clone() {
            Ok(clone) => clone,
            Err(_) => continue,
        });
        let mut request_line = String::new();
        if reader.read_line(&mut request_line).is_err() {
            continue;
        }
        // 残りのヘッダを読み捨てる。**本文の長さだけ覚える**（チャットに答える腕が本文を読み切るため）。
        let mut body_length = 0usize;
        loop {
            let mut line = String::new();
            match reader.read_line(&mut line) {
                Ok(0) => break,
                Ok(_) if line.trim().is_empty() => break,
                Ok(_) => {
                    if let Some((name, value)) = line.split_once(':')
                        && name.trim().eq_ignore_ascii_case("content-length")
                    {
                        body_length = value.trim().parse().unwrap_or(0);
                    }
                }
                Err(_) => break,
            }
        }
        // **本文は読み切ってから答える**（読み残したまま閉じると、相手には応答の前に接続のリセットが届きうる）。
        // 中身は見ない。
        let mut body = vec![0u8; body_length];
        let _ = std::io::Read::read_exact(&mut reader, &mut body);

        // **`/v1/models` だけ答える。** `/api/v0/models` は 404
        // ——本物の `llama-server` と同じ（作業単位 G-2）。
        let path = request_line.split_whitespace().nth(1).unwrap_or("");
        let loading = loading_until.is_some_and(|until| std::time::Instant::now() < until);
        let response = if loading {
            // **本物の `llama-server` が読み込み中に返す本文と同じ形。**
            println!("{LOADING_LINE}（{path}）");
            let body =
                r#"{"error":{"code":503,"message":"Loading model","type":"unavailable_error"}}"#;
            format!(
                "HTTP/1.1 503 Service Unavailable\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
        } else if path.ends_with("/v1/models") {
            // **窓を名乗る腕**（`--pc-ctx`）。名乗らなければ `meta` ごと出さない
            // ——「長さを持っていない上流」も本物に居るので、両方を作れるようにしておく。
            let meta = match &context_length {
                Some(tokens) => format!(",\"meta\":{{\"n_ctx\":{tokens}}}"),
                None => String::new(),
            };
            let body = format!(
                "{{\"object\":\"list\",\"data\":[{{\"id\":{},\"object\":\"model\"{meta}}}]}}",
                json_string(&model)
            );
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
        } else if let Some(reply) = chat_reply
            .as_deref()
            .filter(|_| path.ends_with("/v1/chat/completions"))
        {
            // **チャットに答える腕**（`--pc-chat` / 作業単位 A-28）。ストリーミングでない形だけ。
            let body = format!(
                "{{\"id\":\"chatcmpl-fake\",\"object\":\"chat.completion\",\"created\":1,\"model\":{},\
                 \"choices\":[{{\"index\":0,\"message\":{{\"role\":\"assistant\",\"content\":{}}},\"finish_reason\":\"stop\"}}]}}",
                json_string(&model),
                json_string(reply)
            );
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
        } else {
            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned()
        };
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.flush();
    }
}

/// **自分の写しを孫として起こす**（作業単位 B-90）。**終わりは待たない**（孫は自分で終わる）。
///
/// **標準入出力は全部 `null`**——テストの出力のパイプを、孫の標準出力として掴ませない。
fn spawn_grandchild(pid_file: &str, linger_seconds: u64) {
    let Ok(exe) = std::env::current_exe() else {
        eprintln!("fake llama: 自分の置き場所を読めないので、孫を起こせません");
        return;
    };
    match std::process::Command::new(exe)
        .args([PID_FLAG, pid_file])
        .args([LINGER_FLAG, &linger_seconds.to_string()])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        Ok(child) => println!("fake llama: 孫を起こしました（pid {}）", child.id()),
        Err(err) => eprintln!("fake llama: 孫を起こせません（{err}）"),
    }
}

/// **置かれた名前と受け取った形が合わないときの終了コード**（**本物の `llama` には無い意味**）。
const WRONG_SHAPE_EXIT: i32 = 96;

/// **この偽物が置かれた名前**（拡張子を除き、小文字にしたもの）。読めなければ空。
fn own_name() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|path| {
            path.file_stem()
                .map(|stem| stem.to_string_lossy().to_ascii_lowercase())
        })
        .unwrap_or_default()
}

/// **置かれた名前に対して、受け取った形が違えば、その説明を返す。**
///
/// | 置かれた名前 | 先頭の引数が `serve` | 先頭の引数が `serve` でない |
/// |---|---|---|
/// | `llama-server` | **断る**（本物は知らない引数として断る） | 受ける |
/// | `llama` | 受ける | **断る**（本物は待ち受けない） |
/// | それ以外 | 受ける | 受ける |
fn wrong_shape(name: &str, args: &[String]) -> Option<&'static str> {
    let given_serve = args.first().is_some_and(|first| first == "serve");
    match name {
        "llama-server" if given_serve => {
            Some("llama-server として起こされたのに serve を受け取りました")
        }
        "llama" if !given_serve => Some("llama として起こされたのに serve を受け取っていません"),
        _ => None,
    }
}

/// ワイルドカードを渡されたときの終了コード（**本物の `llama` には無い意味**）。
const WILDCARD_EXIT: i32 = 97;

/// **引数列のどこかに、ワイルドカードの `--host` があるか。**
///
/// `--host <値>` と `--host=<値>` の両方を、**全部**見る。
fn wildcard_host(args: &[String]) -> Option<String> {
    let mut values = Vec::new();
    for (at, arg) in args.iter().enumerate() {
        if arg == "--host" {
            if let Some(value) = args.get(at + 1) {
                values.push(value.clone());
            }
        } else if let Some(value) = arg.strip_prefix("--host=") {
            values.push(value.to_owned());
        }
    }
    values.into_iter().find(|value| {
        let bare = value.trim_start_matches('[').trim_end_matches(']');
        bare.is_empty()
            || bare == "*"
            || bare
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_unspecified())
    })
}

/// **JSON の文字列として綴る。** gguf の絶対パスには `\` が入る（Windows）ので、
/// **素で埋めると JSON が壊れる。**
fn json_string(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 2);
    out.push('"');
    for ch in raw.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}
