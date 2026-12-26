@echo off
rem argus on PATH: the installer puts only bin\ on PATH, and the launcher sits
rem one folder up next to brain\. This runs it so "argus" works by name in any
rem new terminal.
"%~dp0..\argus.cmd" %*
