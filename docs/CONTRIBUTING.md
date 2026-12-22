# Contributing

Issues and pull requests are welcome in the repository of this fork. Say what you want to change before you write much.

Read first: what the program must do ([requirements.html](../requirements.html)), where it stands
([HARDENING_STATUS.md](../HARDENING_STATUS.md)), the rules for code ([AGENTS.md](../AGENTS.md)), and how to compile and test
([scripts/README.md](../scripts/README.md)).

- One pull request solves one problem, on the newest `master`. Each commit compiles.
- Say what happens before and after the change, on which system you have tried it, and what you have not tried.
- A change that makes something safer names the attack that it stops, and takes no function away.
- Update the sentence about it in `HARDENING_STATUS.md`. A fixed point goes away there; a new open one is added.
- A test is good if it can fail for a real fault. Checks of the wording of source or documents are not wanted.
- Sign off your commits (`git commit -s`, Developer Certificate of Origin). Your contribution is under the [license](../LICENCE) of the
  project.

Do not describe a hole in the security in a public issue. If the repository offers “Report a vulnerability”, use that. If not, open an
issue that only asks for a way to reach us. Our manners are described in the
[code of conduct](CODE_OF_CONDUCT.md). There is no automatic build on GitHub.
