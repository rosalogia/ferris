# Build targets used by `sam build` (BuildMethod: makefile). SAM sets ARTIFACTS_DIR.

build-InteractionsFunction:
	cargo lambda build --release --arm64 -p ferris-bot --bin interactions
	cp target/lambda/interactions/bootstrap $(ARTIFACTS_DIR)/

build-WorkerFunction:
	cargo lambda build --release --arm64 -p ferris-bot --bin worker
	cp target/lambda/worker/bootstrap $(ARTIFACTS_DIR)/
