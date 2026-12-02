# squeal.app: `make install` builds a release bundle and copies it to
# $(APP_DIR). `make icon` regenerates assets/squeal.icns from assets/icon.svg
# (needs rsvg-convert: brew install librsvg); the .icns is checked in so
# installing doesn't.
#
# Signing: ad-hoc (`-`) by default, which gives every build a new identity,
# so macOS forgets permissions (e.g. reading 1Password's data for `op`)
# on each install. Set SIGN_ID in .env (gitignored) to a stable identity,
# e.g. SIGN_ID=Apple Development: Your Name (TEAMID); see
# `security find-identity -v -p codesigning`.

-include .env
SIGN_ID ?= -

APP_DIR ?= /Applications
BIN_DIR ?= $(HOME)/.local/bin
VERSION := $(shell sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
BUNDLE  := target/release/squeal.app

.PHONY: build app install install-bin uninstall icon clean

build:
	cargo build --release

app: build
	rm -rf $(BUNDLE)
	mkdir -p $(BUNDLE)/Contents/MacOS $(BUNDLE)/Contents/Resources
	cp target/release/squeal $(BUNDLE)/Contents/MacOS/squeal
	cp assets/squeal.icns $(BUNDLE)/Contents/Resources/squeal.icns
	sed 's/@VERSION@/$(VERSION)/g' assets/Info.plist > $(BUNDLE)/Contents/Info.plist
	codesign --force --sign "$(SIGN_ID)" $(BUNDLE)

install: app
	rm -rf "$(APP_DIR)/squeal.app"
	cp -R $(BUNDLE) "$(APP_DIR)/squeal.app"
	@echo "installed $(APP_DIR)/squeal.app"

# Optional: `squeal` on PATH, pointing into the installed bundle.
install-bin:
	mkdir -p "$(BIN_DIR)"
	ln -sf "$(APP_DIR)/squeal.app/Contents/MacOS/squeal" "$(BIN_DIR)/squeal"

uninstall:
	rm -rf "$(APP_DIR)/squeal.app"
	rm -f "$(BIN_DIR)/squeal"

icon:
	rm -rf target/squeal.iconset
	mkdir -p target/squeal.iconset
	for s in 16 32 128 256 512; do \
		rsvg-convert -w $$s -h $$s assets/icon.svg -o target/squeal.iconset/icon_$${s}x$${s}.png; \
		rsvg-convert -w $$((s*2)) -h $$((s*2)) assets/icon.svg -o target/squeal.iconset/icon_$${s}x$${s}@2x.png; \
	done
	iconutil -c icns target/squeal.iconset -o assets/squeal.icns

clean:
	cargo clean
