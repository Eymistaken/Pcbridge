from ._rust import call


def record(event, fields, drop_none=False):
    return call("audit.record", event, fields)


def write_line(path, line, max_bytes=0):
    call("audit.write_line", path, line, max_bytes)


def append(cfg, event, **fields):
    line = record(event, fields)
    write_line(cfg.audit_log, line, cfg.audit_max_bytes)
    return line
