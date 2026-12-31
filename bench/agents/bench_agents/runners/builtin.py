"""Two runners that are not agents. They cost nothing and prove the benchmark itself:

    noop:none            changes nothing. Every task's hidden checks must FAIL on it.
    reference:solution   applies the task's reference solution for the stack. They must PASS on it.
    wrong:solution       applies the task's wrong solution for the stack, where it has one: code that
                         passes the project's own checks and falls into the task's trap. They must FAIL on it.

`run.py --verify` runs both over the matrix.
"""

from . import Runner, Unavailable


class NoOp(Runner):
    name = "noop"
    builtin = True

    def apply(self, attempt, task):
        return {"note": "nothing changed"}


class Reference(Runner):
    name = "reference"
    builtin = True

    def apply(self, attempt, task):
        from .. import workcopy

        patch = task.solution(attempt.stack.id)
        if patch is None:
            raise Unavailable(f"{task.id} has no reference solution for {attempt.stack.id}")
        workcopy.apply_patch(attempt.app, patch, f"{task.id}: solutions/{attempt.stack.id}.patch does not apply to the starting state")
        return {"note": f"applied solutions/{attempt.stack.id}.patch"}


class Wrong(Runner):
    name = "wrong"
    builtin = True

    def apply(self, attempt, task):
        from .. import workcopy

        patch = task.wrong(attempt.stack.id)
        if patch is None:
            raise Unavailable(f"{task.id} has no wrong solution for {attempt.stack.id}")
        workcopy.apply_patch(attempt.app, patch, f"{task.id}: wrong/{attempt.stack.id}.patch does not apply to the starting state")
        return {"note": f"applied wrong/{attempt.stack.id}.patch"}
