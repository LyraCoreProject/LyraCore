"""Per-trace timing checks. Callers must bind actions and establish eligibility first."""


def immediate(request, response, *, order_ok, eligible=None, update_ms=None, skipped=False):
    """All timestamps are milliseconds from the same clock.

    eligible is the first independently established processing opportunity.
    Neither the response itself nor another run can supply this timestamp.
    """
    if response is None:
        return "missing"
    if request is None:
        return "unchecked anchor"
    if not order_ok or skipped or response < request:
        return "order"
    if eligible is None:
        if response - request <= 100:
            return "clear"
        if update_ms is not None and response - request <= update_ms + 100:
            return "clear"
        return "unchecked opportunity"
    if not request <= eligible <= response:
        return "order"
    return "clear" if response - eligible <= 100 else "late"


def deadline(anchor, observed, duration, *, update_ms, credits_previous=False, first_due=None, skipped=False):
    """Deterministic timer. An update bracket is for discrete source timers only."""
    if observed is None:
        return "missing"
    if skipped or observed < anchor:
        return "order"
    tolerance = min(500, max(100, duration / 100))
    due = anchor + duration
    # Map.cpp processes cast requests before the player update. A fresh
    # SpellEvent can receive that update's elapsed diff in full. Never
    # grant this credit to a timer that starts from an absolute deadline.
    earliest = max(anchor, due - update_ms) if credits_previous else due
    if first_due is not None:
        if not earliest <= first_due <= due + update_ms:
            return "unchecked opportunity"
        lower = upper = first_due
    else:
        lower, upper = earliest, due + update_ms
    if observed < lower - tolerance:
        return "early"
    if observed > upper + tolerance:
        return "late"
    return "clear"


def controls():
    assert immediate(0, 201, order_ok=True) == "unchecked opportunity"
    assert immediate(None, 1, order_ok=True) == "unchecked anchor"
    assert immediate(0, 200, order_ok=True, update_ms=100) == "clear"
    assert immediate(0, 201, order_ok=True, update_ms=100) == "unchecked opportunity"
    assert immediate(0, 201, order_ok=True, eligible=101) == "clear"
    assert immediate(0, 201, order_ok=True, eligible=100) == "late"
    assert immediate(0, 10, order_ok=False) == "order"
    assert immediate(0, 10, order_ok=True, skipped=True) == "order"
    assert immediate(0, None, order_ok=True) == "missing"
    for origin in (0, 226, 1_000_000):
        def check(delta, **kwargs):
            return deadline(origin, origin + delta, 2000, update_ms=100, **kwargs)
        assert check(1899) == "early"
        assert check(1799, credits_previous=True) == "early"
        assert check(1800, credits_previous=True) == "clear"
        assert check(1900) == check(2200) == "clear"
        assert check(2201) == "late"
        assert check(2120, first_due=origin + 2010) == "late"
        assert check(2100, skipped=True) == "order"
    assert deadline(0, 3600501, 3600000, update_ms=0) == "late"


if __name__ == "__main__":
    controls()
