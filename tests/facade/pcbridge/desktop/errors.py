from enum import Enum


class ErrorCategory(str, Enum):
    SAFETY = "safety"
    PERMISSION = "permission"
    CAPABILITY = "capability"
    CAPTURE = "capture"
    COORDINATE = "coordinate"
    ACCESSIBILITY = "accessibility"
    EXECUTION = "execution"
    IPC = "ipc"


ErrorCode = Enum("ErrorCode", {name: name for name in """
    DESKTOP_DISABLED GRANT_REQUIRED GRANT_EXPIRED REVOKED SCREEN_LOCKED LOCK_STATE_UNKNOWN USER_ACTIVE
    ACTIVITY_UNKNOWN RATE_LIMITED PERMISSION_REQUIRED PERMISSION_DENIED DEVICE_NOT_GRANTED UNSUPPORTED
    BACKEND_UNAVAILABLE DEPENDENCY_MISSING FRAME_TIMEOUT STALE_FRAME FRAME_FORMAT_UNSUPPORTED FRAME_TOO_LARGE
    DISPLAY_CHANGED DISPLAY_MAPPING_UNKNOWN IMAGE_DELIVERY_FAILED SHOT_NOT_FOUND SHOT_INVALID SHOT_STALE
    AMBIGUOUS_COORDINATE PASSWORD_FIELD CONFIRMATION_REQUIRED TARGET_MISMATCH ELEMENT_STALE ELEMENT_AMBIGUOUS
    ACTION_UNSUPPORTED TEXT_MISMATCH TIMEOUT CANCELLED EXECUTION_UNKNOWN BUSY RECORDING_ACTIVE
    RECORDING_NOT_FOUND RECORDING_LIMIT RECORDING_FILES BUFFER_NOT_OPEN FRAME_GONE NATIVE_NOT_FOUND
    PROTOCOL_MISMATCH NATIVE_CRASHED INVALID_FRAME""".split()}, type=str)


class DesktopError(RuntimeError):
    def __init__(self, *, code, message, category, retryable, suggested_action, permission_scope=None,
                 backend=None, execution_state=None):
        super().__init__(message)
        self.code, self.message, self.category = ErrorCode(code), message, ErrorCategory(category)
        self.retryable, self.suggested_action = bool(retryable), suggested_action
        self.permission_scope, self.backend = permission_scope, backend
        self.execution_state = execution_state

    def to_dict(self):
        data = {"code": self.code.value, "message": self.message, "category": self.category.value,
                "retryable": self.retryable, "suggested_action": self.suggested_action}
        for name in ("permission_scope", "backend", "execution_state"):
            if getattr(self, name) is not None:
                data[name] = getattr(self, name)
        return data


def from_rust(raw):
    return DesktopError(**raw)


def error_from_decision(decision):
    return DesktopError(
        code=getattr(decision, "code", None) or ErrorCode.UNSUPPORTED, message=decision.reason,
        category=getattr(decision, "category", None) or ErrorCategory.SAFETY,
        retryable=getattr(decision, "retryable", False), suggested_action=getattr(decision, "suggested_action", ""),
        permission_scope=getattr(decision, "permission_scope", None))
