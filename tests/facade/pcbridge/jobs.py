from pathlib import Path

from ._rust import call


class JobStartError(RuntimeError):
    pass


def strip_ansi(text):
    return call("jobs.strip_ansi", text)


def tail_chars(text, limit):
    return call("jobs.tail_chars", text, limit)


def summarize(text, parser):
    return call("jobs.summarize", text, parser)


def parse_claude_stream_json(text):
    return summarize(text, "claude_stream_json")


def parse_agy_json(text):
    return summarize(text, "agy_json")


class JobManager:
    def __init__(self, jobs_dir):
        self.dir = Path(jobs_dir)
        self._number = call("Jobs.new", self.dir, error=OSError)

    def _call(self, name, *args, error=KeyError):
        return call(f"Jobs.{name}", self._number, list(args), error=error)

    def _use_scopes(self, on):
        self._call("use_scopes", on)

    use_scopes = property(fset=_use_scopes)

    def job_dir(self, job_id):
        return self.dir / job_id

    def start(self, *, kind, argv, cwd, label="", parser="plain", timeout=None, extra=None, env=None, pty=False):
        return self._call("start", {
            "kind": kind, "argv": argv, "cwd": cwd, "label": label, "parser": parser, "timeout": timeout or 0,
            "extra": extra or {}, "env": env or {}, "pty": pty}, error=JobStartError)

    def read_meta(self, job_id):
        return self._call("read_meta", job_id)

    def status(self, job_id):
        return self._call("status", job_id)

    def read_log(self, job_id):
        return self._call("read_log", job_id)

    def list_jobs(self, limit=20, only_running=False):
        return self._call("list", limit, only_running)

    def cancel(self, job_id):
        return self._call("cancel", job_id)

    def wait(self, job_id, seconds):
        return self._call("wait", job_id, seconds)
