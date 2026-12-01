#!/bin/sh
# Copy new backup folders to Object Storage with rclone (S3-compatible API).
# Settings come from /etc/vahikosha/offsite.env (see deploy/oracle/README.md).
# It only adds: nothing in the bucket is ever deleted from here, so a damaged server cannot
# wipe the off-site copies. Old copies are removed by the bucket's own retention rule.
set -eu
: "${VK_S3_BUCKET:?}" "${VK_S3_ENDPOINT:?}" "${VK_S3_REGION:?}" "${VK_S3_ACCESS_KEY:?}" "${VK_S3_SECRET_KEY:?}"
export RCLONE_CONFIG_OFFSITE_TYPE=s3
export RCLONE_CONFIG_OFFSITE_PROVIDER=Other
export RCLONE_CONFIG_OFFSITE_ENDPOINT="$VK_S3_ENDPOINT"
export RCLONE_CONFIG_OFFSITE_REGION="$VK_S3_REGION"
export RCLONE_CONFIG_OFFSITE_ACCESS_KEY_ID="$VK_S3_ACCESS_KEY"
export RCLONE_CONFIG_OFFSITE_SECRET_ACCESS_KEY="$VK_S3_SECRET_KEY"
export RCLONE_CONFIG_OFFSITE_FORCE_PATH_STYLE=true
exec rclone copy /var/lib/vahikosha/backups "offsite:${VK_S3_BUCKET}/backups" \
  --immutable --checksum --transfers 2 --log-level NOTICE --config /dev/null
