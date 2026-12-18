-- Run once as the database owner. Provision the login password separately.
CREATE ROLE modbridge_log_writer NOLOGIN NOINHERIT;
CREATE SCHEMA modbridge;
REVOKE ALL ON SCHEMA modbridge FROM PUBLIC;
GRANT USAGE ON SCHEMA modbridge TO modbridge_log_writer;

CREATE TABLE modbridge.log_reports (
	id uuid PRIMARY KEY,
	submitted_at timestamptz NOT NULL DEFAULT now(),
	kind text NOT NULL CHECK (kind IN ('live', 'saved')),
	version text NOT NULL CHECK (length(version) BETWEEN 1 AND 32),
	content text NOT NULL CHECK (octet_length(content) BETWEEN 1 AND 1048576)
);

CREATE INDEX log_reports_submitted_at ON modbridge.log_reports (submitted_at);
REVOKE ALL ON TABLE modbridge.log_reports FROM PUBLIC, modbridge_log_writer;

CREATE FUNCTION modbridge.expire_logs() RETURNS void
	LANGUAGE sql SECURITY DEFINER SET search_path = pg_catalog
	AS $body$
		DELETE FROM modbridge.log_reports WHERE submitted_at <= now() - interval '14 days'
	$body$;

-- Serialize admission across function workers. An acknowledged ID cannot be overwritten.
CREATE FUNCTION modbridge.store_log(
	report_id uuid, log_kind text, app_version text, log_text text
) RETURNS boolean
	LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog
	AS $body$
	BEGIN
		PERFORM pg_advisory_xact_lock(1276871247, 1);
		PERFORM modbridge.expire_logs();
		IF EXISTS (SELECT 1 FROM modbridge.log_reports WHERE id = report_id) THEN
			RETURN true;
		END IF;
		IF (SELECT count(*) FROM modbridge.log_reports
			WHERE submitted_at >= now() - interval '1 minute') >= 30
			OR (SELECT count(*) FROM modbridge.log_reports) >= 5000
			OR (SELECT coalesce(sum(octet_length(content)), 0)
				FROM modbridge.log_reports) + octet_length(log_text) > 134217728 THEN
			RETURN false;
		END IF;
		INSERT INTO modbridge.log_reports (id, kind, version, content)
		VALUES (report_id, log_kind, app_version, log_text);
		RETURN true;
	END
	$body$;

REVOKE ALL ON FUNCTION modbridge.store_log(uuid, text, text, text) FROM PUBLIC;
REVOKE ALL ON FUNCTION modbridge.expire_logs() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION modbridge.store_log(uuid, text, text, text) TO modbridge_log_writer;
GRANT EXECUTE ON FUNCTION modbridge.expire_logs() TO modbridge_log_writer;
