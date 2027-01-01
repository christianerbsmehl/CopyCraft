# Applies the settings of the repository on GitHub. Can run again after a change; needs gh as an admin.
# Rules and security features need a public repository (or a paid plan).
param([string]$Repo = 'christianerbsmehl/CopyCraft')
$ErrorActionPreference = 'Stop'

function Invoke-GitHub([string]$Method, [string]$Path, $Body) {
    $arguments = @('api', '--method', $Method, "repos/$Repo$Path")
    if ($null -ne $Body) { $result = $Body | ConvertTo-Json -Depth 10 | gh @arguments --input - }
    else { $result = gh @arguments }
    if ($LASTEXITCODE -ne 0) { throw "$Method $Path failed" }
    $result
}

Invoke-GitHub PATCH '' @{
    description = 'Audio CD ripper for Windows that says how sure it is about every sector'
    has_wiki = $false; has_projects = $false
    allow_squash_merge = $true; allow_merge_commit = $false; allow_rebase_merge = $false
    squash_merge_commit_title = 'PR_TITLE'; squash_merge_commit_message = 'PR_BODY'
    delete_branch_on_merge = $true; allow_auto_merge = $true
    security_and_analysis = @{
        secret_scanning = @{ status = 'enabled' }
        secret_scanning_push_protection = @{ status = 'enabled' }
    }
} | Out-Null
Invoke-GitHub PUT '/topics' @{ names = @('audio-cd', 'cd-ripper', 'flac', 'rust', 'tauri', 'windows', 'arm64') } | Out-Null

# Dependabot alerts and security updates, private reports of vulnerabilities.
Invoke-GitHub PUT '/vulnerability-alerts' | Out-Null
Invoke-GitHub PUT '/automated-security-fixes' | Out-Null
Invoke-GitHub PUT '/private-vulnerability-reporting' | Out-Null

# Workflows may only read unless they say otherwise, and strangers need an OK before theirs run.
Invoke-GitHub PUT '/actions/permissions/workflow' @{ default_workflow_permissions = 'read'; can_approve_pull_request_reviews = $false } | Out-Null
Invoke-GitHub PUT '/actions/permissions/fork-pr-contributor-approval' @{ approval_policy = 'all_external_contributors' } | Out-Null

$existing = @(Invoke-GitHub GET '/rulesets' | ConvertFrom-Json)
foreach ($file in Get-ChildItem "$PSScriptRoot/../.github/rulesets/*.json") {
    $rules = Get-Content $file -Raw | ConvertFrom-Json
    $old = $existing | Where-Object name -EQ $rules.name
    if ($old) { Invoke-GitHub PUT "/rulesets/$($old.id)" $rules | Out-Null }
    else { Invoke-GitHub POST '/rulesets' $rules | Out-Null }
    "Rules '$($rules.name)' are active"
}
