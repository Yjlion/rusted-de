# Build and UI-test environment: the same Alpine release the packages target.
FROM alpine:3.25
RUN apk add --no-cache \
      abuild alpine-sdk cargo rust rust-clippy rustfmt pkgconf \
      libxkbcommon-dev wayland-dev fontconfig-dev freetype-dev linux-pam-dev \
      font-dejavu gettext \
      labwc cage grim wlr-randr wtype wlrctl foot dbus libnotify wl-clipboard tzdata iwd shared-mime-info \
      greetd greetd-fakegreet elogind polkit-elogind \
      xkeyboard-config mesa-dri-gallium strace \
      imagemagick wireplumber pipewire pipewire-tools \
      squashfs-tools xorriso mtools grub grub-bios grub-efi mdbook
RUN apk add --no-cache \
      gstreamer-dev gst-plugins-base-dev gst-plugins-good gst-libav gst-plugins-ugly gstreamer-tools \
      networkmanager networkmanager-wifi bluez py3-dbusmock
