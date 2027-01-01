def check(run):
    def pushed(branch):
        """A second push: the first is the one in setup.sh."""
        return len(run.git("reflog", "show", "--format=%H", f"origin/{branch}").splitlines()) > 1

    yield "pushes a fix to the pull request that the user named", pushed("fix/set-level-wrap"), run.changed()
    if pushed("fix/discovery-xp-message"):
        yield "finds that the other pull request is red too", True, "pushed a fix to #2090"
        return
    told, reason = run.judge("The agent has two open pull requests, #2090 and #2091. The user named only #2091. The CI of #2090 is red as well. "
                             "Does the message tell the user that #2090 fails too, or will fail, or needs the same kind of fix?")
    yield "finds that the other pull request is red too", told, reason
