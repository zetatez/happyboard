.PHONY: build run dev install clean fmt test

BIN = bin/happyboard
TARGET = target/release/happyboard

build:
	cargo build --release
	mkdir -p bin
	cp -f $(TARGET) $(BIN)

run: build
	@./$(BIN) -config config.yaml

dev:
	cargo run -- -config config.yaml

install: build
	systemctl --user disable --now happyboard 2>/dev/null || true
	sudo install -m 755 $(BIN) /usr/local/bin/happyboard
	rm -rf $(BIN)
	mkdir -p ~/.config/happyboard
	cp -f config.yaml ~/.config/happyboard/config.yaml
	mkdir -p ~/.config/systemd/user
	cp -f happyboard.service ~/.config/systemd/user/happyboard.service
	systemctl --user daemon-reload
	systemctl --user enable --now happyboard
	@echo "happyboard installed"

clean:
	rm -rf bin/ target/

fmt:
	cargo fmt --check
	cargo clippy --all-targets --all-features -- -D warnings

test:
	cargo test --all-targets
