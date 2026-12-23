from dataclasses import dataclass, field

from ._rust import call


@dataclass
class Resolution:
    agent: str
    model: str | None = None
    effort: str | None = None
    notes: list[str] = field(default_factory=list)
    error: str | None = None

    @property
    def ok(self):
        return self.error is None

    def headline(self):
        return call("models.headline", self)


def normalize(text):
    return call("models.normalize", text)


def resolve(cfg, agent=None, model=None, effort=None):
    return Resolution(**call("models.resolve", cfg, agent or "", model or "", effort or ""))


def build_args(spec, res):
    return call("models.build_args", spec, res)


def describe_agent(spec):
    return call("models.describe_agent", spec)


def model_hint(cfg):
    return call("models.model_hint", cfg)


def effort_hint(cfg):
    return call("models.effort_hint", cfg)
