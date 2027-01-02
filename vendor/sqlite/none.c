// Stand-ins for SQLite, for Windows programs that never use it: the linker
// there keeps all of the runtime, which names these. None is ever called.
int sqlite3_open_v2(void) { return 1; }
int sqlite3_close(void) { return 1; }
int sqlite3_busy_timeout(void) { return 1; }
int sqlite3_errmsg(void) { return 1; }
int sqlite3_set_authorizer(void) { return 1; }
int sqlite3_prepare_v2(void) { return 1; }
int sqlite3_finalize(void) { return 1; }
int sqlite3_step(void) { return 1; }
int sqlite3_stmt_readonly(void) { return 1; }
int sqlite3_bind_parameter_count(void) { return 1; }
int sqlite3_bind_text(void) { return 1; }
int sqlite3_changes(void) { return 1; }
int sqlite3_total_changes(void) { return 1; }
int sqlite3_column_decltype(void) { return 1; }
int sqlite3_column_count(void) { return 1; }
int sqlite3_column_name(void) { return 1; }
int sqlite3_column_type(void) { return 1; }
int sqlite3_column_int64(void) { return 1; }
int sqlite3_column_double(void) { return 1; }
int sqlite3_column_text(void) { return 1; }
int sqlite3_column_bytes(void) { return 1; }
