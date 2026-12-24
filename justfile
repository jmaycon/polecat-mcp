_help:
    @just --list --unsorted

# Run every check
test:
    scripts/test.sh

# Build and try the next image without changing or sending anything
image:
    scripts/publish.sh --dry-run

# Publish the next version to Docker Hub, or the one given, such as 1.0.0. Asks for the access token
publish version="":
    scripts/publish.sh {{ quote(version) }}
