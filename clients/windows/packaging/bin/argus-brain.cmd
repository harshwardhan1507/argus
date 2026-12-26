@echo off
rem argus-brain.cmd on PATH: the installer puts only bin\ on PATH, and the
rem brain launcher sits one folder up, next to brain\. This runs it, so
rem "argus-brain.cmd" works by name in any new terminal. Arguments go through,
rem e.g. --port 8799.
"%~dp0..\argus-brain.cmd" %*
