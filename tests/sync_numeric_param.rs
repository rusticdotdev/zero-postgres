#![allow(clippy::panic_in_result_fn, clippy::shadow_unrelated)]

use std::env;

use zero_postgres::conversion::{PgArray, ToParams};
use zero_postgres::protocol::types::oid;
use zero_postgres::sync::Conn;
use zero_postgres::{ConversionReason, Error, ParamsEncodeError, PreparedStatement};

fn get_conn() -> Result<Conn, Error> {
    let db_url =
        env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
    Conn::new(db_url.as_str())
}

// ─── Oracle ─────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
enum Outcome {
    Text(String),
    ServerError(String),
    ClientError(String),
}

impl Outcome {
    fn as_client(&self) -> Self {
        match self {
            Outcome::ServerError(code) => Outcome::ClientError(code.clone()),
            other => other.clone(),
        }
    }

    fn short(&self) -> String {
        match self {
            Outcome::Text(text) => format!("Text({})", shorten(text)),
            other => format!("{other:?}"),
        }
    }
}

fn shorten(text: &str) -> String {
    match text.char_indices().nth(80) {
        Some((end, _)) => format!("{:?}...({} bytes)", &text[..end], text.len()),
        None => format!("{text:?}"),
    }
}

fn sql_literal(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

fn server_outcome(conn: &mut Conn, literal: &str, target: &str) -> Result<Outcome, Error> {
    let sql = format!("SELECT {}::{target}::text", sql_literal(literal));
    match conn.query_first::<(String,)>(&sql) {
        Ok(Some((text,))) => Ok(Outcome::Text(text)),
        Ok(None) => Ok(Outcome::ServerError("no row".to_string())),
        Err(Error::Server(error)) => Ok(Outcome::ServerError(error.sqlstate_code().to_string())),
        Err(error) => Err(error),
    }
}

fn numeric_in_since_16(conn: &mut Conn) -> Result<bool, Error> {
    let row: Option<(bool,)> =
        conn.query_first("SELECT current_setting('server_version_num')::int4 >= 160000")?;
    Ok(row == Some((true,)))
}

fn text_since_16(conn: &mut Conn, text: &str) -> Result<Outcome, Error> {
    match numeric_in_since_16(conn)? {
        true => Ok(Outcome::Text(text.to_string())),
        false => Ok(Outcome::ClientError("22P02".to_string())),
    }
}

fn assert_conn_usable(conn: &mut Conn) -> Result<(), Error> {
    let row: Option<(i32,)> = conn.exec_first("SELECT $1::int4 + 1", (41_i32,))?;
    assert_eq!(row, Some((42,)), "connection unusable after an error");
    let row: Option<(String,)> = conn.query_first("SELECT 'ok'")?;
    assert_eq!(
        row,
        Some(("ok".to_string(),)),
        "connection unusable after an error"
    );
    Ok(())
}

fn client_error_outcome(error: Error) -> Result<Outcome, Error> {
    match error {
        Error::Server(server) => Ok(Outcome::ServerError(server.sqlstate_code().to_string())),
        Error::Encode(ParamsEncodeError::Parameter { source, .. }) => match source.reason {
            ConversionReason::Malformed(_) => Ok(Outcome::ClientError("22P02".to_string())),
            ConversionReason::OutOfRange(_) => Ok(Outcome::ClientError("22003".to_string())),
            reason => Ok(Outcome::ClientError(format!("{reason:?}"))),
        },
        _ => Err(error),
    }
}

fn client_outcome<P: ToParams>(
    conn: &mut Conn,
    stmt: &PreparedStatement,
    params: P,
) -> Result<Outcome, Error> {
    let outcome = match conn.exec_first::<(String,), _, _>(stmt, params) {
        Ok(Some((text,))) => Outcome::Text(text),
        Ok(None) => Outcome::ClientError("no row".to_string()),
        Err(error) => client_error_outcome(error)?,
    };
    if !matches!(outcome, Outcome::Text(_)) {
        assert_conn_usable(conn)?;
    }
    Ok(outcome)
}

struct Oracle {
    conn: Conn,
    stmt: PreparedStatement,
    mismatches: Vec<String>,
    checked: usize,
}

impl Oracle {
    fn new() -> Result<Self, Error> {
        let mut conn = get_conn()?;
        let stmt = conn.prepare_typed("SELECT $1::numeric::text", &[oid::NUMERIC])?;
        Ok(Self {
            conn,
            stmt,
            mismatches: Vec::new(),
            checked: 0,
        })
    }

    fn check_str(&mut self, input: &str) -> Result<(), Error> {
        let server = server_outcome(&mut self.conn, input, "numeric")?;
        let client = client_outcome(&mut self.conn, &self.stmt, (input,))?;
        self.record(input, &server, &client);
        Ok(())
    }

    fn record(&mut self, input: &str, server: &Outcome, client: &Outcome) {
        self.checked += 1;
        if *client != server.as_client() {
            self.mismatches.push(format!(
                "input {}: server {}, client {}",
                shorten(input),
                server.short(),
                client.short()
            ));
        }
    }

    fn check_all<S: AsRef<str>>(&mut self, inputs: &[S]) -> Result<(), Error> {
        for input in inputs {
            self.check_str(input.as_ref())?;
        }
        Ok(())
    }

    fn finish(self) {
        assert!(
            self.mismatches.is_empty(),
            "{} of {} inputs differ between server text input and client encoding:\n{}",
            self.mismatches.len(),
            self.checked,
            self.mismatches.join("\n")
        );
    }
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len() as u64) as usize]
    }

    fn digits(&mut self, count: u64) -> String {
        std::iter::repeat_with(|| char::from(b'0' + self.below(10) as u8))
            .take(count as usize)
            .collect()
    }
}

const INTEGER_DIGITS_MAX: usize = 1 << 17;
const DSCALE_OVERFLOW: usize = 1 << 14;

const C_SPACES: [&str; 6] = [" ", "\t", "\n", "\x0b", "\x0c", "\r"];

// ─── Str Parameters ─────────────────────────────────────────────────────────

#[test]
fn str_binds_to_numeric_parameter() -> Result<(), Error> {
    let mut conn = get_conn()?;
    let typed = conn.prepare_typed("SELECT $1::numeric::text", &[oid::NUMERIC])?;
    let inferred = conn.prepare("SELECT $1::numeric::text")?;
    assert_eq!(typed.param_oids, vec![oid::NUMERIC]);
    assert_eq!(inferred.param_oids, vec![oid::NUMERIC]);

    for stmt in [&typed, &inferred] {
        let row: Option<(String,)> = conn.exec_first(stmt, ("123.4500",))?;
        assert_eq!(row, Some(("123.4500".to_string(),)));
        assert_eq!(
            client_outcome(&mut conn, stmt, ("-1_000e-2",))?,
            text_since_16(&mut conn, "-10.00")?
        );
        assert_eq!(
            client_outcome(&mut conn, stmt, (String::from("0x7FFF"),))?,
            text_since_16(&mut conn, "32767")?
        );
        let row: Option<(String,)> = conn.exec_first(stmt, (Some("NaN"),))?;
        assert_eq!(row, Some(("NaN".to_string(),)));
        let row: Option<(Option<String>,)> = conn.exec_first(stmt, (None::<&str>,))?;
        assert_eq!(row, Some((None,)));
    }

    let row: Option<(String,)> = conn.exec_first("SELECT $1::numeric::text", ("  1.50  ",))?;
    assert_eq!(row, Some(("1.50".to_string(),)));
    Ok(())
}

#[test]
fn str_numeric_errors_keep_connection_usable() -> Result<(), Error> {
    let mut conn = get_conn()?;
    let stmt = conn.prepare("SELECT $1::numeric::text")?;
    for (input, expected) in [
        ("abc", "22P02"),
        ("1e131072", "22003"),
        ("1\u{0}", "22P02"),
        ("\u{0}1", "22P02"),
        ("1\u{0}2", "22P02"),
        ("", "22P02"),
    ] {
        let outcome = client_outcome(&mut conn, &stmt, (input,))?;
        assert_eq!(
            outcome,
            Outcome::ClientError(expected.to_string()),
            "input {input:?}"
        );
        let row: Option<(String,)> = conn.exec_first(&stmt, ("2.5",))?;
        assert_eq!(row, Some(("2.5".to_string(),)));
    }
    Ok(())
}

#[test]
fn str_numeric_raw_sql_uses_server_cast() -> Result<(), Error> {
    let mut conn = get_conn()?;
    let result = conn.exec_first::<(String,), _, _>("SELECT $1::numeric::text", (" 1_0.50 ",));
    match numeric_in_since_16(&mut conn)? {
        true => assert_eq!(result?, Some(("10.50".to_string(),))),
        false => assert_eq!(
            result.as_ref().err().and_then(Error::sqlstate_code),
            Some("22P02"),
            "{result:?}"
        ),
    }
    let err = conn
        .exec_first::<(String,), _, _>("SELECT $1::numeric::text", ("abc",))
        .err();
    assert_eq!(
        err.as_ref().and_then(Error::sqlstate_code),
        Some("22P02"),
        "{err:?}"
    );
    assert_conn_usable(&mut conn)?;
    Ok(())
}

#[test]
fn str_numeric_matches_server_plain_decimals() -> Result<(), Error> {
    let mut oracle = Oracle::new()?;
    let mut inputs = Vec::new();
    let pattern = "1234567890".repeat(5);
    for length in 1..=40 {
        let nines = "9".repeat(length);
        let one_zeros = format!("1{}", "0".repeat(length - 1));
        let one_zeros_one = format!("1{}1", "0".repeat(length.saturating_sub(2)));
        let digits = &pattern[..length];
        inputs.push(nines.clone());
        inputs.push(one_zeros.clone());
        inputs.push(one_zeros_one.clone());
        inputs.push(digits.to_string());
        inputs.push(format!("-{digits}"));
        inputs.push(format!("0.{nines}"));
        inputs.push(format!("0.{}1", "0".repeat(length - 1)));
        inputs.push(format!("0.{one_zeros}"));
        inputs.push(format!(".{digits}"));
        inputs.push(format!("{digits}."));
        inputs.push(format!("{nines}.{nines}"));
        inputs.push(format!("{one_zeros}.{}", "0".repeat(length)));
        inputs.push(format!("-{one_zeros_one}.{one_zeros_one}"));
    }
    for integer_length in 0..=13 {
        for fraction_length in 0..=13 {
            let integer = &pattern[..integer_length];
            let fraction = &pattern[3..3 + fraction_length];
            inputs.push(format!("{integer}.{fraction}"));
            inputs.push(format!(
                "{}.{}",
                "0".repeat(integer_length),
                "0".repeat(fraction_length)
            ));
            inputs.push(format!(
                "{}5.5{}",
                "0".repeat(integer_length),
                "0".repeat(fraction_length)
            ));
            inputs.push(format!(
                "5{}.{}5",
                "0".repeat(integer_length),
                "0".repeat(fraction_length)
            ));
        }
    }
    inputs.extend(
        [
            "000123",
            "0001.2300",
            "00.000",
            "0000",
            "1.0000",
            "1.00000",
            "10000",
            "100000000",
            "0.0001",
            "0.00001",
            "-000.000100",
            "9999.9999",
            "10000.0001",
            "99999999.99999999",
            "100000000.00000001",
        ]
        .map(str::to_string),
    );
    oracle.check_all(&inputs)?;
    oracle.finish();
    Ok(())
}

#[test]
fn str_numeric_matches_server_zero_sign_whitespace() -> Result<(), Error> {
    let mut oracle = Oracle::new()?;
    let mut inputs: Vec<String> = [
        "0", "-0", "+0", "0.000", ".0", "0.", "0e5", "0e-5", "-0.00", "+0.00", "-.0", "+.0", "-0.",
        "-0e-3", "00", "-00.00", "+1", "-1", "+1.5", "-1.5", "++1", "--1", "+-1", "-+1", "+", "-",
        "1-", "1+", "1.5-",
    ]
    .map(str::to_string)
    .to_vec();
    for space in C_SPACES {
        inputs.push(format!("{space}1.5"));
        inputs.push(format!("1.5{space}"));
        inputs.push(format!("{space}{space}-1{space}{space}"));
        inputs.push(format!("1{space}5"));
        inputs.push(format!("1.{space}5"));
        inputs.push(format!("-{space}1"));
        inputs.push(format!("{space}NaN{space}"));
        inputs.push(format!("{space}-Infinity{space}"));
        inputs.push(format!("{space}0x1F{space}"));
        inputs.push(format!("1e5{space}"));
        inputs.push(format!("1e{space}5"));
        inputs.push(space.to_string());
        inputs.push(format!("{space}{space}"));
        inputs.push(format!("{space}.{space}"));
    }
    inputs.push(format!("{}7{}", C_SPACES.concat(), C_SPACES.concat()));
    for odd_space in [
        "\u{a0}", "\u{85}", "\u{3000}", "\u{feff}", "\u{1c}", "\u{1f}",
    ] {
        inputs.push(format!("{odd_space}1"));
        inputs.push(format!("1{odd_space}"));
    }
    oracle.check_all(&inputs)?;
    oracle.finish();
    Ok(())
}

#[test]
fn str_numeric_matches_server_underscores_and_exponents() -> Result<(), Error> {
    let mut oracle = Oracle::new()?;
    let mut inputs: Vec<String> = [
        "1_000",
        "1_000.000_1",
        "_1",
        "1_",
        "1__0",
        "1._5",
        "1_.5",
        "1e1_0",
        "1e_1",
        "1_000_000",
        "1_0e1_0",
        "1_0.0_1e-1_0",
        "0_0",
        "0_0.0_0",
        "-1_2_3_4_5",
        "1_2345.6789_1",
        ".1_2",
        "._1",
        "1_e5",
        "1e5_",
        "1e-_5",
        "1e+_5",
        "_",
        "1_000_",
        "+_1",
        "-_1",
        "1_000_0000_00000",
        "123.456e5",
        "123.456e-5",
        "1E5",
        "1e+5",
        "1e",
        "e5",
        "1e5.5",
        ".5e1",
        "5.e1",
        ".e1",
        "1e+0",
        "1e-0",
        "1E-5",
        "1e05",
        "1e0005",
        "-1.5e3",
        "+1.5E+3",
        "0.000e3",
        "0.000e-3",
        "1.23e1",
        "1.23e2",
        "1.23e3",
        "12345678e-4",
        "9999e-4",
        "99999e-4",
        "0001e2",
        "0.0001e4",
        "1.0000e4",
        "1.00000e4",
        "1e+",
        "1e-",
        "1ee5",
        "1e5e5",
        "1.e",
        "1.5E-1_0",
        "1.5e1__0",
        "1e5 5",
    ]
    .map(str::to_string)
    .to_vec();
    for exponent in 0..=20 {
        inputs.push(format!("1e{exponent}"));
        inputs.push(format!("1e-{exponent}"));
        inputs.push(format!("1.2345e{exponent}"));
        inputs.push(format!("-12345.678e-{exponent}"));
    }
    oracle.check_all(&inputs)?;
    oracle.finish();
    Ok(())
}

#[test]
fn str_numeric_matches_server_special_values() -> Result<(), Error> {
    let mut oracle = Oracle::new()?;
    oracle.check_all(&[
        "NaN",
        "nan",
        "NAN",
        "nAn",
        "+NaN",
        "-NaN",
        "Infinity",
        "-Infinity",
        "+infinity",
        "INFINITY",
        "inf",
        "-inf",
        "+inf",
        "INF",
        "Inf",
        "infinit",
        "infinityx",
        " NaN ",
        "NaNx",
        "nana",
        "Na",
        "In",
        "infinityinfinity",
        "\tinf\n",
        "- inf",
        "-+inf",
        "NaN 1",
        "inf.",
        "Infinity1",
        "infi",
    ])?;
    oracle.finish();
    Ok(())
}

#[test]
fn str_numeric_matches_server_non_decimal_integers() -> Result<(), Error> {
    let mut oracle = Oracle::new()?;
    let mut inputs: Vec<String> = [
        "0x1F",
        "0X1f",
        "-0x10",
        "+0x10",
        "0x_1F",
        "0x1_F",
        "0x",
        "0x_",
        "0x1_",
        "0xG",
        "0x1.5",
        "0x1e5",
        "0o17",
        "0o8",
        "0b101",
        "0b12",
        "0x2710",
        "0x0",
        "00x1",
        "0b",
        "0o",
        "-0b101",
        "+0o777",
        "0B1",
        "0O7",
        "-0x0",
        "0x__1",
        "0x1__0",
        "0o_7",
        "0b_1",
        "0x 1",
        "0x1 ",
        " 0x1",
        "0x-1",
        "0x+1",
        "x1",
        "0xffff",
        "0x10000",
        "0x270F",
        "0x5F5E0FF",
        "0x5F5E100",
        "0b1111111111111111111111111111111111111111111111111111111111111111",
        "0o1777777777777777777777",
        "0x1e",
        "0x1e-5",
        "0xinf",
        "0x1.",
        "0x1p3",
    ]
    .map(str::to_string)
    .to_vec();
    for length in [
        1, 7, 8, 9, 15, 16, 17, 31, 32, 33, 40, 41, 42, 64, 100, 1000,
    ] {
        inputs.push(format!("0x{}", "f".repeat(length)));
        inputs.push(format!("-0x1{}", "0".repeat(length)));
        inputs.push(format!("0o{}", "7".repeat(length)));
        inputs.push(format!("0b{}", "1".repeat(length)));
    }
    inputs.push(format!("0x{}", "f".repeat(108_852)));
    inputs.push(format!("0x{}", "f".repeat(108_853)));
    oracle.check_all(&inputs)?;
    oracle.finish();
    Ok(())
}

#[test]
fn str_numeric_matches_server_junk() -> Result<(), Error> {
    let mut oracle = Oracle::new()?;
    oracle.check_all(&[
        "abc",
        "",
        "+",
        "-",
        ".",
        "--1",
        "+-1",
        "1 2",
        "1,5",
        "\u{ff11}\u{ff12}",
        "1.2.3",
        "..1",
        "1..",
        "1'2",
        "'",
        "1;",
        "\\",
        "1\\",
        "\u{663}",
        "1\u{301}",
        "$1",
        "(1)",
        "1/2",
        "0.5.",
        "e",
        "E",
        "1d5",
        "1f",
        "true",
        "null",
        "NULL",
    ])?;
    oracle.finish();
    Ok(())
}

#[test]
fn str_numeric_matches_server_overflow_boundaries() -> Result<(), Error> {
    let mut oracle = Oracle::new()?;
    let mut inputs: Vec<String> = [
        "1e131071",
        "1e131072",
        "9.999e131071",
        "9.9999e131071",
        "-1e131071",
        "-1e131072",
        "1e-16383",
        "1e-16384",
        "-1e-16383",
        "0e1000000000",
        "0e-16383",
        "0e-16384",
        "0.5e-16382",
        "0.5e-16383",
        "1e1073741823",
        "1e1073741824",
        "1e99999999999",
        "1e-1073741823",
        "1e-1073741824",
        "1e-99999999999",
        "0e1073741823",
        "0e1073741824",
        "0e-1073741823",
        "1.5e131071",
        "15e131071",
        "0.1e131072",
        "0.01e131073",
        "1e-0000000000000000000000000000016383",
        "1e00000000000000000000000000000000000000005",
        "1e2147483647",
        "1e2147483648",
        "1e-2147483648",
        "1e18446744073709551616",
    ]
    .map(str::to_string)
    .to_vec();
    inputs.push(format!("0.{}", "0".repeat(16383)));
    inputs.push(format!("0.{}", "0".repeat(DSCALE_OVERFLOW)));
    inputs.push(format!("0.{}1", "0".repeat(16382)));
    inputs.push(format!("0.{}1", "0".repeat(16383)));
    inputs.push(format!("1.{}", "9".repeat(16383)));
    inputs.push("1".repeat(INTEGER_DIGITS_MAX));
    inputs.push("1".repeat(INTEGER_DIGITS_MAX + 1));
    inputs.push(format!("{}.5", "9".repeat(INTEGER_DIGITS_MAX)));
    inputs.push(format!("{}e-1", "1".repeat(INTEGER_DIGITS_MAX + 1)));
    inputs.push(format!("{}e1", "1".repeat(INTEGER_DIGITS_MAX)));
    inputs.push(format!("{}e-16383", "1".repeat(1000)));
    inputs.push(format!("{}1", "0".repeat(200_000)));
    inputs.push(format!("1_{}1", "1_".repeat(70_000)));
    for junk in ["x", " x", "_", ".5", "e", "e5", "\u{0b}x"] {
        inputs.push(format!("1e131072{junk}"));
        inputs.push(format!("1e-16384{junk}"));
        inputs.push(format!("1e1073741824{junk}"));
        inputs.push(format!("0.{}{junk}", "0".repeat(DSCALE_OVERFLOW)));
        inputs.push(format!("{}{junk}", "1".repeat(INTEGER_DIGITS_MAX + 1)));
    }
    inputs.push(format!("0x{}x", "f".repeat(108_853)));
    oracle.check_all(&inputs)?;
    oracle.finish();
    Ok(())
}

fn random_structured_numeric(rng: &mut Rng) -> String {
    let mut text = String::new();
    if rng.chance(10) {
        text.push_str(rng.pick(&C_SPACES));
    }
    if rng.chance(30) {
        text.push_str(rng.pick(&["+", "-"]));
    }
    let integer_length = rng.below(14);
    let mut integer = rng.digits(integer_length);
    if rng.chance(15) && integer.len() > 1 {
        let at = 1 + rng.below(integer.len() as u64 - 1) as usize;
        integer.insert(at, '_');
    }
    if rng.chance(20) {
        integer = format!("{}{integer}", "0".repeat(rng.below(6) as usize));
    }
    text.push_str(&integer);
    if rng.chance(70) {
        text.push('.');
        let fraction_length = rng.below(14);
        let mut fraction = rng.digits(fraction_length);
        if rng.chance(15) && fraction.len() > 1 {
            let at = 1 + rng.below(fraction.len() as u64 - 1) as usize;
            fraction.insert(at, '_');
        }
        if rng.chance(20) {
            fraction.push_str(&"0".repeat(rng.below(6) as usize));
        }
        text.push_str(&fraction);
    }
    if rng.chance(25) {
        text.push_str(rng.pick(&["e", "E"]));
        text.push_str(rng.pick(&["", "", "+", "-"]));
        let exponent_length = 1 + rng.below(4);
        text.push_str(&rng.digits(exponent_length));
    }
    if rng.chance(5) {
        let at = rng.below(text.len() as u64 + 1) as usize;
        let junk = *rng.pick(&['_', '.', 'e', 'x', ' ', '+', '-', 'a', '0']);
        text.insert(at, junk);
    }
    if rng.chance(10) {
        text.push_str(rng.pick(&C_SPACES));
    }
    text
}

fn random_alphabet_soup(rng: &mut Rng) -> String {
    const ALPHABET: &[u8] = b"0123456789._eE+-xXoObB aAfFnNiI\t_0011";
    let length = rng.below(11);
    std::iter::repeat_with(|| char::from(*rng.pick(ALPHABET)))
        .take(length as usize)
        .collect()
}

#[test]
fn str_numeric_matches_server_random() -> Result<(), Error> {
    let mut oracle = Oracle::new()?;
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for _ in 0..4000 {
        let input = random_structured_numeric(&mut rng);
        oracle.check_str(&input)?;
    }
    for _ in 0..3000 {
        let input = random_alphabet_soup(&mut rng);
        oracle.check_str(&input)?;
    }
    for _ in 0..300 {
        let integer_length = rng.below(60);
        let fraction_length = rng.below(60);
        let input = format!(
            "{}.{}e{}",
            rng.digits(integer_length),
            rng.digits(fraction_length),
            rng.below(400) as i64 - 200
        );
        oracle.check_str(&input)?;
    }
    oracle.finish();
    Ok(())
}

// ─── Float Parameters ───────────────────────────────────────────────────────

fn check_float<T>(oracle: &mut Oracle, value: T, label: &str) -> Result<(), Error>
where
    T: zero_postgres::conversion::ToWireValue
        + std::fmt::Display
        + std::str::FromStr
        + PartialEq
        + Copy,
{
    let literal = value.to_string();
    let server = server_outcome(&mut oracle.conn, &literal, "numeric")?;
    let stmt = oracle.stmt.clone();
    let client = client_outcome(&mut oracle.conn, &stmt, (value,))?;
    oracle.checked += 1;
    let same_value = match (&server, &client) {
        (Outcome::Text(server_text), Outcome::Text(client_text)) => {
            server_text.len() == client_text.len()
                && client_text
                    .parse::<T>()
                    .is_ok_and(|parsed| parsed == value || literal == "NaN")
        }
        _ => false,
    };
    if !same_value {
        oracle.mismatches.push(format!(
            "input {label} {literal}: server {}, client {}",
            server.short(),
            client.short()
        ));
    }
    Ok(())
}

#[test]
fn f64_numeric_matches_server() -> Result<(), Error> {
    let mut oracle = Oracle::new()?;
    for value in [
        0.0,
        -0.0,
        0.1,
        -0.1,
        1.0,
        0.5,
        123.455,
        1e15,
        1e16,
        1e17,
        1e21,
        1e22,
        1e-5,
        1e-7,
        f64::MAX,
        f64::MIN,
        f64::MIN_POSITIVE,
        -f64::MIN_POSITIVE,
        f64::from_bits(1),
        -f64::from_bits(1),
        f64::EPSILON,
        f64::NAN,
        -f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::from(f32::MAX),
        f64::from(0.1_f32),
    ] {
        check_float(&mut oracle, value, "f64")?;
    }
    let mut rng = Rng(0x0123_4567_89AB_CDEF);
    for _ in 0..3000 {
        check_float(&mut oracle, f64::from_bits(rng.next()), "f64")?;
    }
    oracle.finish();
    Ok(())
}

#[test]
fn f32_numeric_matches_server() -> Result<(), Error> {
    let mut oracle = Oracle::new()?;
    for value in [
        0.0_f32,
        -0.0,
        0.1,
        -0.1,
        1.0,
        f32::MAX,
        f32::MIN,
        f32::MIN_POSITIVE,
        f32::from_bits(1),
        f32::EPSILON,
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
    ] {
        check_float(&mut oracle, value, "f32")?;
    }
    let mut rng = Rng(0xFEDC_BA98_7654_3210);
    for _ in 0..3000 {
        check_float(&mut oracle, f32::from_bits(rng.next() as u32), "f32")?;
    }
    oracle.finish();
    Ok(())
}

// ─── Crate Decimal Parameters ───────────────────────────────────────────────

#[cfg(feature = "with-rust-decimal")]
#[test]
fn rust_decimal_numeric_matches_server_and_round_trips() -> Result<(), Error> {
    use rust_decimal::Decimal;

    let mut oracle = Oracle::new()?;
    let round_trip = oracle.conn.prepare_typed("SELECT $1", &[oid::NUMERIC])?;
    let mut values = vec![
        Decimal::ZERO,
        Decimal::ONE,
        Decimal::NEGATIVE_ONE,
        Decimal::MAX,
        Decimal::MIN,
        Decimal::new(0, 3),
        Decimal::from_parts(0, 0, 0, true, 5),
        Decimal::new(1, 28),
        Decimal::new(-1, 28),
        Decimal::new(i64::MAX, 0),
        Decimal::new(i64::MIN, 0),
        Decimal::new(i64::MAX, 19),
        Decimal::from_parts(u32::MAX, u32::MAX, 0, false, 0),
        Decimal::from_parts(0, 0, 1, false, 0),
        Decimal::from_parts(u32::MAX, u32::MAX, 0, true, 28),
        Decimal::from_parts(0, 0, 1, false, 28),
        Decimal::from_parts(u32::MAX, u32::MAX, u32::MAX, false, 1),
        Decimal::from_parts(u32::MAX, u32::MAX, u32::MAX, true, 27),
        Decimal::new(10000, 0),
        Decimal::new(10000, 4),
        Decimal::new(100_000_000, 8),
        Decimal::new(12_345, 2),
    ];
    for scale in 0..=28 {
        values.push(Decimal::from_parts(
            u32::MAX,
            u32::MAX,
            u32::MAX,
            false,
            scale,
        ));
        values.push(Decimal::from_parts(1, 0, 0, true, scale));
        values.push(Decimal::from_parts(0, 0, 0, false, scale));
        values.push(Decimal::from_parts(0x5F5E_1000, 0, 0, false, scale));
        values.push(Decimal::from_parts(u32::MAX, u32::MAX, 0, false, scale));
        values.push(Decimal::from_parts(0, 0, 1, true, scale));
    }
    let mut rng = Rng(0x1357_9BDF_2468_ACE0);
    for _ in 0..2000 {
        let bits = rng.next();
        values.push(Decimal::from_parts(
            rng.next() as u32,
            rng.next() as u32,
            (rng.next() as u32) >> rng.below(33).min(31),
            bits & 1 == 1,
            rng.below(29) as u32,
        ));
    }
    for value in values {
        let literal = value.to_string();
        let server = server_outcome(&mut oracle.conn, &literal, "numeric")?;
        let stmt = oracle.stmt.clone();
        let client = client_outcome(&mut oracle.conn, &stmt, (value,))?;
        oracle.record(&format!("Decimal {literal}"), &server, &client);

        let row: Option<(Decimal,)> = oracle.conn.exec_first(&round_trip, (value,))?;
        let decoded = row.map(|(decoded,)| decoded);
        if decoded != Some(value) || decoded.map(|decoded| decoded.scale()) != Some(value.scale()) {
            oracle.mismatches.push(format!(
                "Decimal round trip {literal} (scale {}): got {decoded:?} (scale {:?})",
                value.scale(),
                decoded.map(|decoded| decoded.scale())
            ));
        }
    }
    oracle.finish();
    Ok(())
}

#[cfg(feature = "with-bigdecimal")]
#[test]
fn bigdecimal_numeric_matches_server_and_round_trips() -> Result<(), Error> {
    use bigdecimal::BigDecimal;
    use bigdecimal::num_bigint::BigInt;

    let mut oracle = Oracle::new()?;
    let round_trip = oracle.conn.prepare_typed("SELECT $1", &[oid::NUMERIC])?;

    let zero_scale_3 = BigDecimal::new(BigInt::from(0), 3);
    let row: Option<(String,)> = oracle.conn.exec_first(&oracle.stmt, (&zero_scale_3,))?;
    assert_eq!(row, Some(("0.000".to_string(),)));

    let parse = |text: &str| text.parse::<BigInt>().unwrap_or_default();
    let mut values: Vec<(BigInt, i64)> = vec![
        (BigInt::from(0), 0),
        (BigInt::from(0), 3),
        (BigInt::from(0), -3),
        (BigInt::from(0), 16383),
        (BigInt::from(0), DSCALE_OVERFLOW as i64),
        (BigInt::from(1), 0),
        (BigInt::from(-1), 0),
        (BigInt::from(1), 16383),
        (BigInt::from(1), DSCALE_OVERFLOW as i64),
        (BigInt::from(1), 1 - INTEGER_DIGITS_MAX as i64),
        (BigInt::from(1), -(INTEGER_DIGITS_MAX as i64)),
        (BigInt::from(-1), -5),
        (BigInt::from(123), -2),
        (BigInt::from(12_345), -1),
        (BigInt::from(10_000), 4),
        (BigInt::from(100_000_000), 8),
        (BigInt::from(u64::MAX), 0),
        (BigInt::from(u64::MAX), 10),
        (BigInt::from(u64::MAX) + 1, 20),
        (-BigInt::from(u64::MAX) - 1, 19),
        (BigInt::from(u128::MAX), 38),
        (parse(&"9".repeat(1001)), 0),
        (parse(&"9".repeat(1001)), 500),
        (parse(&format!("-1{}", "0".repeat(1500))), 1500),
        (parse(&format!("1{}1", "0".repeat(2000))), 3),
        (parse(&"1".repeat(INTEGER_DIGITS_MAX)), 0),
        (parse(&"1".repeat(INTEGER_DIGITS_MAX + 1)), 0),
        (parse(&"1".repeat(INTEGER_DIGITS_MAX + 1)), 1),
    ];
    let mut rng = Rng(0xDEAD_BEEF_CAFE_F00D);
    for _ in 0..1500 {
        let length = 1 + rng.below(80);
        let sign = match rng.chance(50) {
            true => "-",
            false => "",
        };
        let digits = parse(&format!("{sign}{}", rng.digits(length)));
        let scale = rng.below(120) as i64 - 30;
        values.push((digits, scale));
    }

    for (unscaled, scale) in values {
        let literal = format!("{unscaled}e{}", -scale);
        let value = BigDecimal::new(unscaled, scale);
        let server = server_outcome(&mut oracle.conn, &literal, "numeric")?;
        let stmt = oracle.stmt.clone();
        let client = client_outcome(&mut oracle.conn, &stmt, (&value,))?;
        oracle.record(&format!("BigDecimal {literal}"), &server, &client);
        if value.sign() != bigdecimal::num_bigint::Sign::NoSign {
            let display = value.to_string();
            let server = server_outcome(&mut oracle.conn, &display, "numeric")?;
            oracle.record(&format!("BigDecimal Display {display}"), &server, &client);
        }

        if matches!(client, Outcome::Text(_)) {
            let row: Option<(BigDecimal,)> = oracle.conn.exec_first(&round_trip, (&value,))?;
            let decoded = row.map(|(decoded,)| decoded);
            let scale_kept =
                decoded.as_ref().map(BigDecimal::fractional_digit_count) == Some(scale.max(0));
            if decoded.as_ref() != Some(&value) || !scale_kept {
                oracle.mismatches.push(format!(
                    "BigDecimal round trip {} scale {scale}: got {:?}",
                    shorten(&literal),
                    decoded.map(|decoded| shorten(&decoded.to_string()))
                ));
            }
        }
    }
    oracle.finish();
    Ok(())
}

#[cfg(feature = "with-fraction")]
#[test]
fn fraction_numeric_matches_server_and_round_trips() -> Result<(), Error> {
    use fraction::{BigFraction, Fraction};

    let mut oracle = Oracle::new()?;
    let round_trip = oracle.conn.prepare_typed("SELECT $1", &[oid::NUMERIC])?;

    let mut cases: Vec<(Fraction, String)> = vec![
        (Fraction::new(0_u64, 1_u64), "0".to_string()),
        (Fraction::new_neg(0_u64, 1_u64), "0".to_string()),
        (Fraction::new(1_u64, 2_u64), "0.5".to_string()),
        (Fraction::new_neg(1_u64, 8_u64), "-0.125".to_string()),
        (Fraction::new(1_u64, 1024_u64), "0.0009765625".to_string()),
        (Fraction::new(10_u64, 100_u64), "0.1".to_string()),
        (Fraction::new(u64::MAX, 1_u64), u64::MAX.to_string()),
        (
            Fraction::new(1_u64, 1_u64 << 63),
            format!(
                "0.{}108420217248550443400745280086994171142578125",
                "0".repeat(18)
            ),
        ),
        (Fraction::new(3_u64, 10_000_u64), "0.0003".to_string()),
        (
            Fraction::new(123_456_789_u64, 10_000_u64),
            "12345.6789".to_string(),
        ),
        (Fraction::nan(), "NaN".to_string()),
        (Fraction::infinity(), "Infinity".to_string()),
        (Fraction::neg_infinity(), "-Infinity".to_string()),
    ];
    let mut rng = Rng(0x0F0F_0F0F_1234_5678);
    for _ in 0..1000 {
        let numerator = rng.next() >> rng.below(64);
        let twos = rng.below(20) as u32;
        let fives = rng.below(20) as u32;
        let denominator = (1_u64 << twos) * 5_u64.pow(fives);
        let fraction = match rng.chance(50) {
            true => Fraction::new_neg(numerator, denominator),
            false => Fraction::new(numerator, denominator),
        };
        let scale = twos.max(fives) as usize;
        let unscaled = u128::from(numerator)
            * 2_u128.pow(scale as u32 - twos)
            * 5_u128.pow(scale as u32 - fives);
        let digits = format!("{unscaled:0>width$}", width = scale + 1);
        let (integer, fraction_digits) = digits.split_at(digits.len() - scale);
        let sign = match fraction.is_sign_negative() && numerator != 0 {
            true => "-",
            false => "",
        };
        cases.push((fraction, format!("{sign}{integer}.{fraction_digits}")));
    }

    for (fraction, literal) in cases {
        let server = server_outcome(&mut oracle.conn, &literal, "numeric")?;
        let server = match server {
            Outcome::Text(text) => {
                let row: Option<(String,)> = oracle.conn.query_first(&format!(
                    "SELECT CASE WHEN {lit}::numeric IN ('NaN', 'Infinity', '-Infinity') THEN {lit}::numeric ELSE trim_scale({lit}::numeric) END::text",
                    lit = sql_literal(&text)
                ))?;
                Outcome::Text(row.map(|(text,)| text).unwrap_or_default())
            }
            other => other,
        };
        let stmt = oracle.stmt.clone();
        let client = client_outcome(&mut oracle.conn, &stmt, (&fraction,))?;
        oracle.record(
            &format!("Fraction {fraction} = {literal}"),
            &server,
            &client,
        );

        let row: Option<(Fraction,)> = oracle.conn.exec_first(&round_trip, (&fraction,))?;
        let decoded = row.map(|(decoded,)| decoded);
        let same = match (&decoded, fraction.is_nan()) {
            (Some(decoded), true) => decoded.is_nan(),
            (decoded, false) => decoded.as_ref() == Some(&fraction),
            (None, true) => false,
        };
        if !same {
            oracle
                .mismatches
                .push(format!("Fraction round trip {fraction}: got {decoded:?}"));
        }
    }

    let third = Fraction::new(1_u64, 3_u64);
    let err = oracle
        .conn
        .exec_first::<(String,), _, _>(&oracle.stmt, (&third,))
        .err();
    assert!(
        matches!(
            &err,
            Some(Error::Encode(ParamsEncodeError::Parameter { source, .. }))
                if matches!(source.reason, ConversionReason::PrecisionLoss(_))
        ),
        "{err:?}"
    );
    assert_conn_usable(&mut oracle.conn)?;

    let big = BigFraction::new(
        fraction::BigUint::from(1_u8),
        fraction::BigUint::from(2_u8).pow(DSCALE_OVERFLOW as u32),
    );
    let stmt = oracle.stmt.clone();
    let client = client_outcome(&mut oracle.conn, &stmt, (&big,))?;
    assert_eq!(
        client,
        Outcome::ClientError("22003".to_string()),
        "1/2^16384"
    );
    let big = BigFraction::new(
        fraction::BigUint::from(1_u8),
        fraction::BigUint::from(2_u8).pow(16383_u32),
    );
    let client = client_outcome(&mut oracle.conn, &stmt, (&big,))?;
    assert!(
        matches!(&client, Outcome::Text(text) if text.len() == DSCALE_OVERFLOW + 1),
        "1/2^16383: {}",
        client.short()
    );

    oracle.finish();
    Ok(())
}

// ─── Storing ────────────────────────────────────────────────────────────────

#[test]
fn insert_into_numeric_columns_matches_server() -> Result<(), Error> {
    let mut conn = get_conn()?;
    conn.query_drop(
        "CREATE TEMP TABLE numeric_store (id int4 PRIMARY KEY, plain numeric, money numeric(10,2))",
    )?;
    let insert = conn.prepare(
        "INSERT INTO numeric_store VALUES ($1, $2, $3) RETURNING plain::text || '|' || money::text",
    )?;
    assert_eq!(
        insert.param_oids,
        vec![oid::INT4, oid::NUMERIC, oid::NUMERIC]
    );

    let mut mismatches = Vec::new();
    let mut inserted = 0_i64;
    let mut id = 0_i32;
    let mut compare = |conn: &mut Conn,
                       literal: &str,
                       client: &dyn Fn(&mut Conn, i32) -> Result<Outcome, Error>|
     -> Result<Outcome, Error> {
        id += 2;
        let sql = format!(
            "INSERT INTO numeric_store VALUES ({}, {lit}, {lit}) RETURNING plain::text || '|' || money::text",
            id,
            lit = sql_literal(literal)
        );
        let server = match conn.query_first::<(String,)>(&sql) {
            Ok(Some((text,))) => Outcome::Text(text),
            Ok(None) => Outcome::ServerError("no row".to_string()),
            Err(Error::Server(error)) => Outcome::ServerError(error.sqlstate_code().to_string()),
            Err(error) => return Err(error),
        };
        let client = client(conn, id + 1)?;
        if matches!(server, Outcome::Text(_)) {
            inserted += 2;
        }
        if client != server && client != server.as_client() {
            mismatches.push(format!(
                "store {literal:?}: server {}, client {}",
                server.short(),
                client.short()
            ));
        }
        Ok(client)
    };

    let str_inputs = [
        "123.455",
        "123.454",
        "-123.455",
        "0.005",
        "-0.005",
        "0.004",
        "99999999.99",
        "99999999.994",
        "99999999.995",
        "-99999999.995",
        "100000000",
        "1e8",
        "1e7",
        "12345678.9",
        "NaN",
        "Infinity",
        "-inf",
        "1_000.555",
        "0x10",
        " 42 ",
        "abc",
        "1e-3",
        "1e131072",
        "0.000",
    ];
    for input in str_inputs {
        let outcome = compare(&mut conn, input, &|conn, id| {
            let outcome = match conn.exec_first::<(String,), _, _>(&insert, (id, input, input)) {
                Ok(Some((text,))) => Outcome::Text(text),
                Ok(None) => Outcome::ServerError("no row".to_string()),
                Err(error) => client_error_outcome(error)?,
            };
            assert_conn_usable(conn)?;
            Ok(outcome)
        })?;
        if input == "99999999.995" {
            assert_eq!(outcome, Outcome::ServerError("22003".to_string()));
        }
    }

    for value in [
        123.455_f64,
        -0.005,
        0.125,
        99_999_999.99,
        99_999_999.995,
        1e300,
        5e-324,
    ] {
        compare(&mut conn, &value.to_string(), &|conn, id| {
            let outcome = match conn.exec_first::<(String,), _, _>(&insert, (id, value, value)) {
                Ok(Some((text,))) => Outcome::Text(text),
                Ok(None) => Outcome::ServerError("no row".to_string()),
                Err(error) => client_error_outcome(error)?,
            };
            assert_conn_usable(conn)?;
            Ok(outcome)
        })?;
    }

    #[cfg(feature = "with-rust-decimal")]
    for value in [
        rust_decimal::Decimal::new(123_455, 3),
        rust_decimal::Decimal::new(-5, 3),
        rust_decimal::Decimal::new(99_999_999_995, 3),
        rust_decimal::Decimal::MAX,
        rust_decimal::Decimal::new(1, 28),
    ] {
        compare(&mut conn, &value.to_string(), &|conn, id| {
            let outcome = match conn.exec_first::<(String,), _, _>(&insert, (id, value, value)) {
                Ok(Some((text,))) => Outcome::Text(text),
                Ok(None) => Outcome::ServerError("no row".to_string()),
                Err(error) => client_error_outcome(error)?,
            };
            assert_conn_usable(conn)?;
            Ok(outcome)
        })?;
    }

    let row: Option<(i64,)> = conn.query_first("SELECT count(*) FROM numeric_store")?;
    assert_eq!(row, Some((inserted,)));
    let row: Option<(i64,)> = conn.query_first(
        "SELECT count(*) FROM numeric_store s JOIN numeric_store c ON c.id = s.id + 1 \
         WHERE s.plain IS NOT DISTINCT FROM c.plain AND s.plain::text = c.plain::text \
         AND s.money IS NOT DISTINCT FROM c.money AND s.money::text = c.money::text",
    )?;
    assert_eq!(row, Some((inserted / 2,)));
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
    Ok(())
}

// ─── Arrays ─────────────────────────────────────────────────────────────────

fn check_array<T: zero_postgres::conversion::ToWireValue>(
    conn: &mut Conn,
    stmt: &PreparedStatement,
    array: PgArray<T>,
    literal: &str,
    mismatches: &mut Vec<String>,
) -> Result<(), Error> {
    let server = server_outcome(conn, literal, "numeric[]")?;
    let client = client_outcome(conn, stmt, (array,))?;
    if client != server.as_client() {
        mismatches.push(format!(
            "array {literal}: server {}, client {}",
            server.short(),
            client.short()
        ));
    }
    Ok(())
}

#[test]
fn numeric_arrays_match_server() -> Result<(), Error> {
    let mut conn = get_conn()?;
    let stmt = conn.prepare("SELECT $1::numeric[]::text")?;
    assert_eq!(stmt.param_oids, vec![oid::NUMERIC_ARRAY]);
    let mut mismatches = Vec::new();

    let strings = [
        "1.50",
        "-0",
        "NaN",
        "Infinity",
        "1_000",
        "0x1F",
        "1e-3",
        "12345.6789",
    ];
    check_array(
        &mut conn,
        &stmt,
        PgArray::new(&[strings.len()], &[1], strings.to_vec())?,
        &format!("{{{}}}", strings.join(",")),
        &mut mismatches,
    )?;
    check_array(
        &mut conn,
        &stmt,
        PgArray::new(&[2], &[1], vec![String::from("1"), String::from("2.000")])?,
        "{1,2.000}",
        &mut mismatches,
    )?;
    check_array(
        &mut conn,
        &stmt,
        PgArray::new(&[2, 2], &[1, 1], vec!["1", "2.5", "-3", "4e2"])?,
        "{{1,2.5},{-3,4e2}}",
        &mut mismatches,
    )?;
    check_array(
        &mut conn,
        &stmt,
        PgArray::new(&[3], &[-1], vec![Some("1"), None, Some("3.0")])?,
        "[-1:1]={1,NULL,3.0}",
        &mut mismatches,
    )?;
    check_array(
        &mut conn,
        &stmt,
        PgArray::new(&[2], &[1], vec!["1", "abc"])?,
        "{1,abc}",
        &mut mismatches,
    )?;
    check_array(
        &mut conn,
        &stmt,
        PgArray::new(&[2], &[1], vec!["1", "1e131072"])?,
        "{1,1e131072}",
        &mut mismatches,
    )?;
    check_array(
        &mut conn,
        &stmt,
        PgArray::<&str>::new(&[0], &[1], vec![])?,
        "{}",
        &mut mismatches,
    )?;
    check_array(
        &mut conn,
        &stmt,
        PgArray::<&str>::new(&[], &[], vec![])?,
        "{}",
        &mut mismatches,
    )?;

    let floats = [
        0.1_f64,
        -0.0,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        1e-7,
        5e-324,
    ];
    let float_literal = format!("{{{}}}", floats.map(|value| value.to_string()).join(","));
    check_array(
        &mut conn,
        &stmt,
        PgArray::new(&[floats.len()], &[1], floats.to_vec())?,
        &float_literal,
        &mut mismatches,
    )?;
    let floats32 = [0.1_f32, f32::MAX, f32::MIN_POSITIVE];
    check_array(
        &mut conn,
        &stmt,
        PgArray::new(&[floats32.len()], &[1], floats32.to_vec())?,
        &format!("{{{}}}", floats32.map(|value| value.to_string()).join(",")),
        &mut mismatches,
    )?;

    #[cfg(feature = "with-rust-decimal")]
    {
        use rust_decimal::Decimal;
        let decimals = [
            Decimal::new(150, 2),
            Decimal::MAX,
            Decimal::MIN,
            Decimal::new(1, 28),
            Decimal::new(0, 5),
        ];
        check_array(
            &mut conn,
            &stmt,
            PgArray::new(&[decimals.len()], &[1], decimals.to_vec())?,
            &format!("{{{}}}", decimals.map(|value| value.to_string()).join(",")),
            &mut mismatches,
        )?;
    }

    #[cfg(feature = "with-bigdecimal")]
    {
        use bigdecimal::BigDecimal;
        use bigdecimal::num_bigint::BigInt;
        let values = vec![
            BigDecimal::new(BigInt::from(0), 3),
            BigDecimal::new(BigInt::from(-12_345), 2),
            BigDecimal::new(BigInt::from(7), -4),
        ];
        check_array(
            &mut conn,
            &stmt,
            PgArray::new(&[values.len()], &[1], values)?,
            "{0.000,-123.45,70000}",
            &mut mismatches,
        )?;
    }

    let row: Option<(String,)> = conn.exec_first(&stmt, (PgArray::new(&[1], &[1], vec!["7"])?,))?;
    assert_eq!(row, Some(("{7}".to_string(),)));
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
    Ok(())
}

// ─── Mixed Parameters ───────────────────────────────────────────────────────

#[test]
fn zero_and_many_parameters_with_numeric() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let row: Option<(i32,)> = conn.exec_first("SELECT 7", ())?;
    assert_eq!(row, Some((7,)));
    let no_params = conn.prepare("SELECT 'x'::text")?;
    let row: Option<(String,)> = conn.exec_first(&no_params, ())?;
    assert_eq!(row, Some(("x".to_string(),)));

    let mixed = conn.prepare(
        "SELECT $1::int4, $2::text, $3::numeric::text, $4::bool, $5::bytea, $6::int8, \
         $7::numeric::text, $8::float8, $9::numeric::text, $10::int2, $11::text, $12::numeric::text",
    )?;
    type Mixed = (
        i32,
        String,
        String,
        bool,
        Vec<u8>,
        i64,
        String,
        f64,
        Option<String>,
        i16,
        String,
        String,
    );
    for _ in 0..3 {
        let row: Option<Mixed> = conn.exec_first(
            &mixed,
            (
                42_i32,
                "hello",
                "123.45",
                true,
                vec![0_u8, 1, 255],
                -9_i64,
                2.5_f64,
                1.5_f64,
                None::<&str>,
                i16::MIN,
                "",
                " -1.6e1 ",
            ),
        )?;
        assert_eq!(
            row,
            Some((
                42,
                "hello".to_string(),
                "123.45".to_string(),
                true,
                vec![0, 1, 255],
                -9,
                "2.5".to_string(),
                1.5,
                None,
                i16::MIN,
                String::new(),
                "-16".to_string(),
            ))
        );
        let err = conn
            .exec_first::<Mixed, _, _>(
                &mixed,
                (
                    42_i32,
                    "hello",
                    "12.3.4",
                    true,
                    vec![1_u8],
                    0_i64,
                    2.5_f64,
                    1.5_f64,
                    None::<&str>,
                    0_i16,
                    "",
                    "1",
                ),
            )
            .err();
        assert!(
            matches!(
                &err,
                Some(Error::Encode(ParamsEncodeError::Parameter { index: 2, .. }))
            ),
            "{err:?}"
        );
    }

    let raw: Option<(i32, String, bool)> =
        conn.exec_first("SELECT $1 + 1, $2 || 'x', NOT $3", (1_i32, "a", false))?;
    assert_eq!(raw, Some((2, "ax".to_string(), true)));

    let count = 100;
    let sql = format!(
        "SELECT ({})::text",
        (1..=count)
            .map(|index| format!("${index}::numeric"))
            .collect::<Vec<_>>()
            .join(" + ")
    );
    let sum = conn.prepare(&sql)?;
    let params: Vec<String> = (1..=count).map(|index| format!("{index}.01")).collect();
    let row: Option<(String,)> = conn.exec_first(&sum, &params)?;
    assert_eq!(row, Some(("5051.00".to_string(),)));
    let mut bad = params.clone();
    if let Some(last) = bad.last_mut() {
        *last = "1e".to_string();
    }
    let err = conn.exec_first::<(String,), _, _>(&sum, &bad).err();
    assert!(
        matches!(
            &err,
            Some(Error::Encode(ParamsEncodeError::Parameter {
                index: 99,
                ..
            }))
        ),
        "{err:?}"
    );
    let row: Option<(String,)> = conn.exec_first(&sum, &params)?;
    assert_eq!(row, Some(("5051.00".to_string(),)));
    Ok(())
}

#[test]
fn exec_batch_with_numeric_str() -> Result<(), Error> {
    let mut conn = get_conn()?;
    conn.query_drop("CREATE TEMP TABLE numeric_batch (n numeric, m numeric(6,1))")?;
    let insert = conn.prepare("INSERT INTO numeric_batch VALUES ($1, $2)")?;
    conn.exec_batch_drop(
        &insert,
        &[
            ("1.25", "1.25"),
            ("1e3", "-0.05"),
            ("NaN", "1.6e1"),
            ("-0", " 7 "),
        ],
    )?;
    let rows: Vec<(String, String)> =
        conn.query_collect("SELECT n::text, m::text FROM numeric_batch ORDER BY ctid")?;
    assert_eq!(
        rows,
        vec![
            ("1.25".to_string(), "1.3".to_string()),
            ("1000".to_string(), "-0.1".to_string()),
            ("NaN".to_string(), "16.0".to_string()),
            ("0".to_string(), "7.0".to_string()),
        ]
    );

    let err = conn
        .exec_batch_drop(&insert, &[("2", "2"), ("x", "2"), ("3", "3")])
        .err();
    assert!(matches!(&err, Some(Error::Encode(_))), "{err:?}");
    assert_conn_usable(&mut conn)?;

    let err = conn
        .exec_batch_drop(&insert, &[("2", "2"), ("3", "123456")])
        .err();
    assert_eq!(
        err.as_ref().and_then(Error::sqlstate_code),
        Some("22003"),
        "{err:?}"
    );
    assert_conn_usable(&mut conn)?;

    let rows: Vec<(String,)> =
        conn.query_collect("SELECT n::text FROM numeric_batch ORDER BY ctid")?;
    assert_eq!(rows.len(), 4, "{rows:?}");
    conn.exec_batch_drop(&insert, &[("5", "5")])?;
    let row: Option<(i64,)> = conn.query_first("SELECT count(*) FROM numeric_batch")?;
    assert_eq!(row, Some((5,)));
    Ok(())
}
