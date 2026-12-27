//! Postgres' own parser, by the few functions of its C interface that are used here.
use serde_json::Value;
use std::ffi::{CStr, CString, c_char, c_int};

#[repr(C)]
struct PgError {
    message: *mut c_char,
    funcname: *mut c_char,
    filename: *mut c_char,
    lineno: c_int,
    cursorpos: c_int,
    context: *mut c_char,
}
#[repr(C)]
struct ParseResult {
    parse_tree: *mut c_char,
    stderr_buffer: *mut c_char,
    error: *mut PgError,
}
#[repr(C)]
struct PlpgsqlResult {
    plpgsql_funcs: *mut c_char,
    error: *mut PgError,
}
unsafe extern "C" {
    fn pg_query_parse(input: *const c_char) -> ParseResult;
    fn pg_query_free_parse_result(r: ParseResult);
    fn pg_query_parse_plpgsql(input: *const c_char) -> PlpgsqlResult;
    fn pg_query_free_plpgsql_parse_result(r: PlpgsqlResult);
}

/// Safety: `e` and `t` are what the library gave back, and are read before it frees them.
unsafe fn read(t: *const c_char, e: *const PgError) -> Result<Value, String> {
    unsafe {
        if !e.is_null() {
            return Err(CStr::from_ptr((*e).message).to_string_lossy().into_owned());
        }
        serde_json::from_slice(CStr::from_ptr(t).to_bytes()).map_err(|e| e.to_string())
    }
}
/// The statements of a text, as Postgres reads them.
pub fn parse(sql: &str) -> Result<Value, String> {
    let c = CString::new(sql).map_err(|_| "a zero in the text".to_string())?;
    unsafe {
        let r = pg_query_parse(c.as_ptr());
        let v = read(r.parse_tree, r.error);
        pg_query_free_parse_result(r);
        v
    }
}
/// The body of a function or a DO block written in PL/pgSQL, given with the statement that holds it.
pub fn plpgsql(sql: &str) -> Result<Value, String> {
    let c = CString::new(sql).map_err(|_| "a zero in the text".to_string())?;
    unsafe {
        let r = pg_query_parse_plpgsql(c.as_ptr());
        let v = read(r.plpgsql_funcs, r.error).or_else(|e| {
            // The library leaves the comma out between two items of some lists.
            if r.error.is_null() {
                serde_json::from_str(&CStr::from_ptr(r.plpgsql_funcs).to_string_lossy().replace("}{", "},{"))
                    .map_err(|_| e)
            } else {
                Err(e)
            }
        });
        pg_query_free_plpgsql_parse_result(r);
        v
    }
}
