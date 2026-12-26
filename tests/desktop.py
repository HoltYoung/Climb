"""Run in a graphical session after installing the RPM. Never starts a trial."""
import runpy
from gi.repository import GLib

app = runpy.run_path("/usr/bin/climb-desktop", run_name="climb_ui_test")["Climb"]()
checks = []


draw = app.draw


def check(hw, status):
    app.draw = draw
    try:
        draw(hw, status)
        assert app.machine and not app.loading
        print(app.model.get_label(), app.subtitle.get_label(), app.go.get_label())
        interval = {"pct": 3, "low": 2, "high": 4}
        trial = {"change": {"Test": "power"}, "stage": "Confirmation", "kept": True,
                 "verdict": {"score": interval, "interactive": interval, "throughput": interval,
                             "energy": interval, "reason": "Fixture"}}
        app.draw(app.machine, {"active": True, "recent": [trial], "goal": "balanced",
                               "message": "Synthetic", "total": 1, "tested": 1})
        assert len(app.items) == 1 and app.go.get_label() == "Pause & Restore"
        app.draw(app.machine, {"active": False, "recovery_pending": True})
        assert not app.go.get_sensitive() and app.restore.get_sensitive()
        checks.append(True)
    finally:
        app.quit()
    return False


app.draw = check
GLib.timeout_add_seconds(20, app.quit)
app.run()
assert checks == [True]
