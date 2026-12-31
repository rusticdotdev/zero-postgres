pub type SessionState = Vec<(String, Option<String>)>;

pub const SELECT_SESSION_STATE: &str = "
    SELECT 'settings' AS kind, string_agg(name || '=' || setting, ', ' ORDER BY name)
        FROM pg_settings WHERE source = 'session'
    UNION ALL SELECT 'session user', session_user::text
    UNION ALL SELECT 'current user', current_user::text
    UNION ALL SELECT 'temp table', to_regclass('pg_temp.session_table')::text
    UNION ALL SELECT 'prepared statements', string_agg(name, ', ') FROM pg_prepared_statements
    UNION ALL SELECT 'cursors', string_agg(name, ', ') FROM pg_cursors
    UNION ALL SELECT 'channels', string_agg(channel, ', ')
        FROM pg_listening_channels() AS channel
    UNION ALL SELECT 'advisory locks', string_agg(objid::text, ', ')
        FROM pg_locks WHERE locktype = 'advisory' AND pid = pg_backend_pid()
    ORDER BY kind";

pub const CHANGE_SESSION_STATE: &str = "
    DROP SEQUENCE IF EXISTS session_sequence;
    CREATE SEQUENCE session_sequence;
    SELECT nextval('session_sequence');
    SET search_path TO pg_catalog;
    SET timezone TO 'Asia/Seoul';
    SET statement_timeout TO '1min';
    CREATE TEMP TABLE session_table ();
    PREPARE session_statement AS SELECT 1;
    DECLARE session_cursor CURSOR WITH HOLD FOR SELECT 1;
    LISTEN session_channel;
    SELECT pg_advisory_lock_shared(32);
    SET SESSION AUTHORIZATION pg_monitor;
    SET ROLE pg_read_all_stats";

pub const SELECT_LAST_SEQUENCE_VALUE: &str = "SELECT lastval()";
pub const LAST_SEQUENCE_VALUE_NOT_DEFINED: &str = "55000";
pub const DROP_SEQUENCE: &str = "DROP SEQUENCE session_sequence";
