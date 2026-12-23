# SPDX-License-Identifier: GPL-3.0-only

BUILD ?= build
SYSROOT := $(shell rustc --print sysroot)
RUSTLIB := $(SYSROOT)/lib/rustlib/$(shell rustc --print host-tuple)/bin
OBJCOPY := LD_LIBRARY_PATH=$(SYSROOT)/lib $(RUSTLIB)/rust-objcopy
LLD := LD_LIBRARY_PATH=$(SYSROOT)/lib $(RUSTLIB)/rust-lld -flavor gnu

BOOTLOADER_BIN := $(BUILD)/librecalc-bootloader.bin
KERNEL_BIN := $(BUILD)/librecalc-kernel.bin
TRAMPOLINE_BIN := $(BUILD)/librecalc-bootloader-table.bin
APPS_BIN := $(BUILD)/apps.bin
LIBRARY_BIN := $(BUILD)/graphite-ui.bin
LIBRARY_ELF := $(BUILD)/graphite-ui.elf
LIBRARY_SYMBOLS := $(BUILD)/graphite-ui.sym
FIRMWARE_BIN := $(BUILD)/librecalc-firmware.bin
FLASH_START := 0x90000000
SHARED_EXPORTS := librecalc_ui_draw librecalc_ui_text_size librecalc_ui_key_text librecalc_i18n_lookup librecalc_float_parse librecalc_float_fmt \
	librecalc_ui_children librecalc_ui_measure librecalc_ui_arrange \
	librecalc_cas_set_angle_mode librecalc_cas_eval librecalc_cas_assign librecalc_cas_from_eigenmath librecalc_cas_has_variables \
	librecalc_expr_parse librecalc_expr_eval \
	librecalc_editor_parse librecalc_editor_draw librecalc_editor_wrap librecalc_editor_keys librecalc_editor_text librecalc_editor_before librecalc_editor_node librecalc_editor_type_str librecalc_editor_paste librecalc_editor_horizontal librecalc_editor_home librecalc_editor_vertical librecalc_editor_backspace \
	librecalc_motion_shown librecalc_motion_at librecalc_ui_render librecalc_ui_slide librecalc_ui_focus librecalc_ui_typed librecalc_ui_math_editor librecalc_ui_status_bar librecalc_ui_button librecalc_ui_list_row librecalc_ui_math_field \
	librecalc_num_format librecalc_sort_f64 librecalc_solve_roots librecalc_solve_bisect librecalc_solve_extrema librecalc_solve_golden librecalc_solve_integral librecalc_solve_derivative librecalc_solve_linear_system librecalc_solve_polynomial_roots \
	librecalc_var_get librecalc_var_set librecalc_var_del librecalc_vars librecalc_save librecalc_saved librecalc_save_failed librecalc_copy librecalc_paste librecalc_take_cut librecalc_take_copy librecalc_take_paste \
	librecalc_plot_window_valid librecalc_plot_window_x_at librecalc_plot_window_y_at librecalc_plot_window_column librecalc_plot_window_row librecalc_plot_window_zoom librecalc_plot_window_pan librecalc_plot_window_navigate librecalc_plot_tick_step librecalc_plot_tick_label librecalc_plot_plot_new librecalc_plot_plot_blank librecalc_plot_plot_axes librecalc_plot_plot_pixel librecalc_plot_plot_rect librecalc_plot_plot_text_at librecalc_plot_plot_label librecalc_plot_plot_runs librecalc_plot_plot_add_run librecalc_plot_plot_push_runs librecalc_plot_plot_curve librecalc_plot_plot_curve_between librecalc_plot_plot_segment librecalc_plot_plot_polyline librecalc_plot_plot_dot librecalc_plot_plot_cross librecalc_plot_plot_bar librecalc_plot_plot_fill_under librecalc_plot_plot_vertical librecalc_plot_plot_horizontal librecalc_plot_plot_cursor librecalc_plot_plot_push librecalc_plot_plot_finish
APP_ORDER := calculation grapher solver probability sequences statistics redox elements python units settings
TEST_PACKAGES := librecalc-numeric librecalc-eigenmath librecalc-math librecalc-i18n librecalc-abi \
	graphite-ui graphite-plot librecalc-probability librecalc-statistics librecalc-solver librecalc-browser
APPS := home $(APP_ORDER) $(filter-out home $(APP_ORDER),$(sort $(notdir $(wildcard apps/*))))

.PHONY: all bootloader kernel eadk sdk test clean release

all: bootloader kernel eadk
	python3 tools/pack_dfu.py $(BOOTLOADER_BIN) $(TRAMPOLINE_BIN) $(FIRMWARE_BIN) $(BUILD)/librecalc.dfu

$(BUILD):
	mkdir -p $@

test:
	cargo test --target $(shell rustc --print host-tuple) $(addprefix --package ,$(TEST_PACKAGES))

clean:
	rm -rf $(BUILD)
	cargo clean

release:
	@test -n "$(VERSION)" || { echo "usage: make release VERSION=x.y.z" >&2; exit 1; }
	tools/release.sh $(VERSION)

bootloader: | $(BUILD)
	cargo build --release --package librecalc-bootloader
	cp target/thumbv7em-none-eabihf/release/librecalc-bootloader $(BUILD)/librecalc-bootloader.elf
	$(OBJCOPY) -O binary --remove-section=.trampoline $(BUILD)/librecalc-bootloader.elf $(BOOTLOADER_BIN)
	$(OBJCOPY) -O binary --only-section=.trampoline $(BUILD)/librecalc-bootloader.elf $(TRAMPOLINE_BIN)
	python3 tools/pack_dfu.py $(BOOTLOADER_BIN) $(TRAMPOLINE_BIN) $(BUILD)/librecalc-bootloader.dfu

eadk: | $(BUILD)
	cargo build --release --package librecalc-eadk
	cp target/thumbv7em-none-eabihf/release/liblibrecalc_eadk.a $(BUILD)/eadk.a

sdk: eadk kernel
	rm -rf $(BUILD)/librecalc-sdk
	mkdir -p $(BUILD)/librecalc-sdk/lib $(BUILD)/librecalc-sdk/tools
	cp -r kernel/eadk/include LICENSE $(FIRMWARE_BIN) $(BUILD)/librecalc-sdk/
	cp $(BUILD)/eadk.a $(BUILD)/librecalc-sdk/lib/
	cp tools/lcnwa.py tools/lcpy.py tools/pack_dfu.py $(BUILD)/librecalc-sdk/tools/
	git describe --tags --always --dirty > $(BUILD)/librecalc-sdk/VERSION
	tar -czf $(BUILD)/librecalc-sdk.tar.gz -C $(BUILD) librecalc-sdk

kernel: | $(BUILD)
	cargo build --release --package graphite-ui-library
	cargo build --release $(addprefix --package librecalc-,$(APPS))
	cargo build --release --package librecalc-kernel
	$(OBJCOPY) -O binary target/thumbv7em-none-eabihf/release/librecalc-kernel $(KERNEL_BIN)
	@set -eu; \
	app_align=32; \
	kernel_size=$$(stat -c %s $(KERNEL_BIN)); \
	library_start=$$((($(FLASH_START) + kernel_size + 15) & ~15)); \
	$(LLD) -T tools/library.ld --gc-sections --defsym=__shared_flash=$$library_start \
		$(addprefix --undefined=,$(SHARED_EXPORTS)) target/thumbv7em-none-eabihf/release/libgraphite_ui_library.a -o $(LIBRARY_ELF); \
	$(OBJCOPY) -O binary $(LIBRARY_ELF) $(LIBRARY_BIN); \
	$(OBJCOPY) --only-keep-debug --strip-all $(addprefix --keep-symbol=,$(SHARED_EXPORTS)) $(LIBRARY_ELF) $(LIBRARY_SYMBOLS); \
	apps_start=$$(((library_start + $$(stat -c %s $(LIBRARY_BIN)) + app_align - 1) & ~(app_align - 1))); \
	: > $(APPS_BIN); \
	for app in $(APPS); do \
		truncate -s %$$app_align $(APPS_BIN); \
		address=$$((apps_start + $$(stat -c %s $(APPS_BIN)))); \
		$(LLD) -T tools/app.ld --gc-sections --just-symbols=$(LIBRARY_SYMBOLS) --defsym=__app_flash=$$address \
			-u _start -u __app_name -u __app_icon -u __app_flags -u __app_heap \
			target/thumbv7em-none-eabihf/release/liblibrecalc_$$app.a -o $(BUILD)/$$app.elf; \
		$(OBJCOPY) -O binary $(BUILD)/$$app.elf $(BUILD)/$$app.bin; \
		cat $(BUILD)/$$app.bin >> $(APPS_BIN); \
	done; \
	apps_end=$$((apps_start + $$(stat -c %s $(APPS_BIN)))); \
	cargo rustc --release --package librecalc-kernel -- \
		-C link-arg=--defsym=__apps_start=$$apps_start -C link-arg=--defsym=__apps_end=$$apps_end \
		-C link-arg=--defsym=__boot_app=$$apps_start; \
	cp target/thumbv7em-none-eabihf/release/librecalc-kernel $(BUILD)/librecalc-kernel.elf; \
	$(OBJCOPY) -O binary $(BUILD)/librecalc-kernel.elf $(KERNEL_BIN); \
	test "$$(stat -c %s $(KERNEL_BIN))" = "$$kernel_size" || { echo "Kernel size changed after relinking" >&2; exit 1; }; \
	cp $(KERNEL_BIN) $(FIRMWARE_BIN); \
	truncate -s $$((library_start - $(FLASH_START))) $(FIRMWARE_BIN); \
	cat $(LIBRARY_BIN) >> $(FIRMWARE_BIN); \
	truncate -s $$((apps_start - $(FLASH_START))) $(FIRMWARE_BIN); \
	cat $(APPS_BIN) >> $(FIRMWARE_BIN)
