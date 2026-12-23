# Ouro chapters

Start with the [source guide](../src/lib.rs) for the Rust API or [Where Ouro began](origins.md) for the design history.

## Ouro and the greenhouse

Chapter 00 needs no installation. To follow the experiments, run `make greenhouse` from `lib/` with [these tools](../README.md#build-and-test) and `shasum`. Read the [numbered steps in `main`](../examples/greenhouse/main.rs) alongside the output.

- **00** [What would you trust a system to do for you?](00-purpose.md) introduces the problem, the four questions, and the three parts.
- **01** [How Ouro describes itself](01-architecture.md) introduces the greenhouse, the four questions, and the six rules.
- **02** [Follow a drop of water](02-language.md) traces a unit from its declaration to a calculation.
- **03** [Who can speak for the meter?](03-ownership.md) follows a writer claim through a handoff.
- **04** [What starts together](04-releases.md) explains who approves the program and its starting permissions.
- **05** [What the proofs establish](05-proofs.md) connects each guarantee to the code and the experiments you can repeat.

## Records and permissions

- **06** [When should you stop trusting a record?](06-lifecycle.md) follows the missing orchid tray.
- **07** [When do two counts make a rate?](07-counters.md) separates what the instrument knows from what the Foundation can calculate.
- **08** [Before the first reading](08-bootstrap.md) shows how to check the language before the first writer arrives.
- **09** [Who can speak for the greenhouse?](09-authority.md) follows a credential, a grant, and a writer through a handoff and a delegated read.
- **10** [Which tray did you mean?](10-mutation.md) follows a correction to an address that has changed hands.
- **11** [Who can tell that a note changed?](11-disclosure.md) follows a private edit through a reader’s view and a watch.
- **12** [What should survive the night?](12-recovery.md) follows a count of sunflower seeds and a visitor’s invitation through a restart.

## Requests, decisions, and views

- **13** [Did the vent open?](13-admission.md) separates agreeing to a setting, accepting a request, and reporting what happened.
- **14** [Which change took effect?](14-live.md) follows two gardeners from approval to publication and the evidence left behind.
- **15** [Who can change a reading?](15-enforcement.md) follows a meter that leaves and returns while an old report is still on its way.
- **16** [What can a visitor see?](16-client.md) shows how a page link can reveal a hidden tray and how the client follows a reading across a change of meter.
- **17** [Did the tray move?](17-watches.md) follows two visitors who agree on where the orchids are and remember different journeys.
- **18** [Did anyone check the vent?](18-submissions.md) follows an accepted inspection to a locked door and asks what the gardener can conclude if the answer never arrives.
- **19** [Is this still my inspection?](19-connection.md) follows a receipt into the next morning, when the first job number appears again.

## Approvals and guarantees

- **20** [Who belongs in the greenhouse?](20-inventory.md) explains why a spare with no rights can start and a missing declaration stops launch.
- **21** [What did I just approve?](21-review.md) follows two corrections to the same note and a decision that can be used only once.
- **22** [Did the gardener need to ask twice?](22-outcomes.md) separates acceptance, publication, and the outcome of an inspection.
- **23** [Which program took over?](23-upgrades.md) asks how a trial can succeed while the next observation gives us a reason to withhold trust.
- **24** [Why these six rules?](24-independence.md) asks which rules a meter needs to make a safe write and which questions a safe write leaves unanswered.

## Evidence and purpose

- **25** [What else uses the shared valve?](25-navigation.md) follows a relationship in both directions and finds the decision behind a setting.
- **26** [What does a dry tray tell us?](26-evidence.md) separates a reading, a claim, and a possible explanation.
- **27** [Can I trust it to water the right tray?](27-purpose.md) challenges the four questions and follows a perfectly governed write through crossed hoses.
- **28** [Should we use the last dose?](28-viability.md) asks how much a successful day tells us about the next one.
- **29** [Did we promise the right thing?](29-adequacy.md) tests a watering rule against the condition of the seedlings’ tray.

## Investigation and prediction

- **30** [When should an investigator ask?](30-investigation.md) tests whether a failed lookup calls for a measurement, a way to find it, or a decision from the owner.
- **31** [Can we find out without changing everyone's route?](31-experiment.md) compares a saved observation, a directed probe, and a temporary change that could be interrupted.
- **32** [What would prove us wrong?](32-prediction.md) follows a failed prediction, two explanations that fit the past, and one new test that can tell them apart.
- **33** [Where did the explanation come from?](33-discovery.md) shows how an investigator can discover which differences matter and make a prediction that fails.
- **34** [What do we need to observe?](34-distinction.md) turns identical descriptions with different outcomes into a question a new instrument could answer.
- **37** [What would change?](37-predictions.md) predicts what one addition would do to a selection, shows how to check the extracted Rust in Lean, and leaves recovery open.

## Search and retrieval

- **38** [Where did this value appear?](38-search.md) finds a disclosed scalar and preserves its source.
- **39** [Can I come back to this record?](39-archive.md) keeps an ordered source on disk and follows search hits to their disclosed neighbors.
- **40** [Which passages match these words?](40-recall.md) ranks disclosed passages by word or vector matches and checks the source again before quoting it.
