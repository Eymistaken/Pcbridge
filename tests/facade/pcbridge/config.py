import dataclasses
from dataclasses import dataclass, field
from pathlib import Path

from . import paths as pathslib
from ._rust import call, path as _path

FACTS = call("config.facts")
CONFIG_VERSION, EX_CONFIG = FACTS["version"], FACTS["exit_code"]
_TOP_KEYS = set(FACTS["top_keys"])
_SECTION_KEYS = {section: set(keys) for section, keys in FACTS["section_keys"]}


class ConfigError(SystemExit):
    @property
    def message(self):
        return str(self)


def _spec(name, facts, **extra):
    """A dataclass with the fields and the defaults Rust says it has."""
    fields = [(key, kind, field(default_factory=lambda value=value: type(value)(value))
               if isinstance(value, (list, dict)) else field(default=value)) for key, kind, value in facts]
    return dataclasses.make_dataclass(name, fields, namespace=extra, module=__name__)


DesktopSpec = _spec("DesktopSpec", FACTS["desktop"])


class _Agent:
    selectable_models = property(lambda self: list(self.models))
    known_models = property(lambda self: [*self.models, *self.restricted_models, *self.blocked_models])

    def efforts_for(self, model):
        return list(self.model_efforts.get(model, self.efforts))


_AgentFields = _spec("AgentSpec", FACTS["agent"])


@dataclass(init=False)
class AgentSpec(_AgentFields, _Agent):
    """`name` is the key of the block and no field of it."""

    def __init__(self, name="", **fields):
        super().__init__(**fields)
        self.name = name


@dataclass
class NativeSpec:
    capture: str = "auto"
    input: str = "auto"
    accessibility: str = "auto"
    binary_path: Path | None = None


@dataclass
class Config:
    public_url: str
    host: str
    port: int
    mcp_path: str
    password: str
    static_token: str
    access_token_ttl: int
    refresh_token_ttl: int
    auth_code_ttl: int
    max_failed_attempts: int
    lockout_seconds: int
    manual_redirect: bool
    default_workdir: Path
    state_dir: Path
    max_output_chars: int
    default_job_timeout: int
    max_sync_timeout: int
    agents: dict[str, AgentSpec]
    inline_images: str = "true"
    default_agent: str = "claude"
    desktop: DesktopSpec = field(default_factory=DesktopSpec)
    native: NativeSpec = field(default_factory=NativeSpec)
    audit_max_bytes: int = 5_000_000
    link_ttl_seconds: int = 300
    upload_max_mb: int = 512
    download_max_mb: int = 2048
    tools_profile: str = "full"
    remote_tools_profile: str = "same"
    keep_awake: bool = False
    shell_program: str = ""
    source_path: Path = Path()
    source_kind: str = "explicit"
    config_version: int = CONFIG_VERSION
    warnings: list[str] = field(default_factory=list)

    @property
    def has_password(self):
        return bool(self.password)

    def __getattr__(self, name):
        if name not in ("mcp_url", "jobs_dir", "db_path", "audit_log", "pointer_pos_file", "agent_shot_path",
                        "shot_search_dirs"):
            raise AttributeError(name)
        value = call("config.places", self)[name]
        if name == "mcp_url":
            return value
        return [Path(v) for v in value] if isinstance(value, list) else Path(value)


def from_rust(raw):
    raw = dict(raw)
    raw["agents"] = {name: AgentSpec(name=name, **spec) for name, spec in raw["agents"].items()}
    raw["desktop"] = DesktopSpec(**raw["desktop"])
    raw["native"] = NativeSpec(**{**raw["native"], "binary_path": _path(raw["native"]["binary_path"])})
    for key in ("default_workdir", "state_dir", "source_path"):
        raw[key] = Path(raw[key])
    return Config(**raw)


@dataclass
class MigrationResult:
    source: Path
    dest: Path
    from_version: int
    to_version: int
    backup: Path | None
    changed: bool


def locate_config(explicit=None):
    pathslib.legacy_known()
    path, kind = call("config.locate", explicit, error=ConfigError)
    return Path(path), kind


def find_config(explicit=None):
    return locate_config(explicit)[0]


def load_config(explicit=None, *, check_state=True):
    pathslib.legacy_known()
    return from_rust(call("config.load", explicit, check_state, error=ConfigError))


def load_config_hardened(explicit=None):
    pathslib.legacy_known()
    cfg, keys = call("config.load_hardened", explicit, error=ConfigError)
    return from_rust(cfg), keys


def migrate_text(text):
    return tuple(call("config.migrate_text", text))


def migrate_config(source, dest=None):
    raw = call("config.migrate", source, dest or pathslib.config_file(), error=OSError)
    return MigrationResult(**{**raw, **{key: _path(raw[key]) for key in ("source", "dest", "backup")}})


def read_keep_awake(path):
    return call("config.keep_awake_now", path)


def read_password(path):
    return call("config.password_now", path or "")


def _unknown_key_warnings(raw):
    return call("config.unknown_keys", raw)


def _backup(path):
    return _path(call("config.backup", path, error=OSError))


def complete(cfg):
    """A config with every field, from one that a test made with some of them."""
    if isinstance(cfg, Config):
        return cfg
    given = vars(cfg)
    base = Config(public_url="http://localhost:8765", host="127.0.0.1", port=8765, mcp_path="/mcp", password="",
                  static_token="", access_token_ttl=60, refresh_token_ttl=60, auth_code_ttl=60,
                  max_failed_attempts=3, lockout_seconds=60, manual_redirect=False, default_workdir=Path("/"),
                  state_dir=Path("/"), max_output_chars=12000, default_job_timeout=1800, max_sync_timeout=120,
                  agents={})
    names = {f.name for f in dataclasses.fields(Config)}
    for name in names & set(given):
        value = given[name]
        if name in ("desktop", "native") and not dataclasses.is_dataclass(value):
            spec = getattr(base, name)
            value = dataclasses.replace(spec, **{k: v for k, v in vars(value).items() if hasattr(spec, k)})
        setattr(base, name, value)
    return base
