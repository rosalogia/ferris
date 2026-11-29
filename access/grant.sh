#!/usr/bin/env bash
# Create or update contributor access for a module: an Identity Center group "ferris-<module>"
# and a permission set scoped to that module. Run with credentials for the Organization's
# management account:
#
#   FERRIS_ACCOUNT_ID=123456789012 AWS_PROFILE=management access/grant.sh checkin
#
# Then add the module's contributors to the group in the Identity Center console.
set -euo pipefail

module="${1:?usage: access/grant.sh <module>}"
account="${FERRIS_ACCOUNT_ID:?set FERRIS_ACCOUNT_ID to the ferris account ID}"
ferris_region="${FERRIS_REGION:-us-east-2}"
# Identity Center lives in one region; set SSO_REGION if it isn't us-east-1
sso_region="${SSO_REGION:-us-east-1}"

read -r instance_arn identity_store < <(aws sso-admin list-instances --region "$sso_region" \
  --query 'Instances[0].[InstanceArn,IdentityStoreId]' --output text)
if [[ -z "$instance_arn" || "$instance_arn" == "None" ]]; then
  echo "No Identity Center instance found in $sso_region (set SSO_REGION?)" >&2
  exit 1
fi

aws cloudformation deploy \
  --region "$sso_region" \
  --stack-name "ferris-access-$module" \
  --template-file "$(dirname "$0")/module.yaml" \
  --no-fail-on-empty-changeset \
  --parameter-overrides \
    ModuleName="$module" \
    InstanceArn="$instance_arn" \
    IdentityStoreId="$identity_store" \
    FerrisAccountId="$account" \
    FerrisRegion="$ferris_region"

echo "Done. Add contributors to the Identity Center group ferris-$module."
