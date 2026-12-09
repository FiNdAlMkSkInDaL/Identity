# From the repository root, build with cargo build --locked --release -p identityd --target-dir target
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$identityd = Join-Path (Split-Path -Parent $PSScriptRoot) 'target\release\identityd.exe'
if (-not (Test-Path -LiteralPath $identityd -PathType Leaf)) {
    throw 'From the repository root, run cargo build --locked --release -p identityd --target-dir target.'
}

function Invoke-Delta([string[]]$Arguments, [string]$CandidateJson) {
    if ($PSBoundParameters.ContainsKey('CandidateJson')) {
        $OutputEncoding = [System.Text.UTF8Encoding]::new($false)
        $output = $CandidateJson | & $identityd --root $workspace @Arguments --candidate-json-stdin
    } else {
        $output = & $identityd --root $workspace @Arguments
    }
    if ($LASTEXITCODE -ne 0) { throw "identityd $($Arguments[0]) exited with code $LASTEXITCODE." }
    ($output -join [Environment]::NewLine) | ConvertFrom-Json
}

function Confirm-Edge($Edges, $From, $Relationship, $To) {
    $match = $Edges | Where-Object {
        $_.source_node_id -eq $From -and $_.relationship_type -eq $Relationship -and $_.target_node_id -eq $To
    }
    if (-not $match) { throw "Missing edge $From $Relationship $To" }
    Write-Output "$From  $Relationship  $To"
}

$tempParent = (Resolve-Path -LiteralPath ([IO.Path]::GetTempPath())).ProviderPath
$exampleName = 'identity-writeback-' + [guid]::NewGuid().ToString('N')
$exampleDir = New-Item -ItemType Directory -Path (Join-Path $tempParent $exampleName)
$workspace = Join-Path $exampleDir.FullName 'ledger'
try {
    $candidate = [ordered]@{
        schema_version = 1
        source = 'agent-delta:example'
        outcome_state = 'UPDATED'
        summary = 'Updated the project review schedule.'
        entities = @('Orchard Project')
        attributes = @(@{ key = 'review_day'; value = 'Monday' })
        requires_review = $false
        review_required_categories = @()
    }

    $preview = Invoke-Delta 'agent-delta-preview' ($candidate | ConvertTo-Json -Depth 5)
    $reviewedJson = $preview | ConvertTo-Json -Depth 5
    Write-Output $reviewedJson
    $validation = Invoke-Delta 'agent-delta-validate' $reviewedJson
    if (-not $validation.valid) { throw 'The reviewed outcome failed validation.' }
    if (Test-Path -LiteralPath $workspace) { throw 'Preview or validation created the ledger.' }
    Write-Output 'Validated the reviewed outcome.'

    $commit = @('agent-delta-commit', '--json')
    $first = Invoke-Delta $commit $reviewedJson
    $retry = Invoke-Delta $commit $reviewedJson
    if ($first.write_status -ne 'created' -or $retry.write_status -ne 'existing' -or
        -not $first.node_id -or $retry.node_id -ne $first.node_id) {
        throw 'The retry did not return the existing node.'
    }
    Write-Output "Monday  $($first.write_status)   $($first.node_id)"
    Write-Output "Monday  $($retry.write_status)  $($retry.node_id)"

    $preview.attributes[0].value = 'Tuesday'
    $revisedJson = $preview | ConvertTo-Json -Depth 5
    $revised = Invoke-Delta $commit $revisedJson
    if ($revised.write_status -ne 'created' -or -not $revised.node_id -or $revised.node_id -eq $first.node_id) {
        throw 'The changed review day did not create a distinct node.'
    }
    Write-Output "Tuesday $($revised.write_status)   $($revised.node_id)"

    $originalNode = Invoke-Delta @('agent-delta-show', '--node-id', $first.node_id)
    $revisedNode = Invoke-Delta @('agent-delta-show', '--node-id', $revised.node_id)
    if ($originalNode.delta_attributes.review_day -ne 'Monday' -or $revisedNode.delta_attributes.review_day -ne 'Tuesday') {
        throw 'The stored review days differ from the submitted outcomes.'
    }

    $history = Invoke-Delta @('agent-delta-edges', '--node-id', $revised.node_id)
    Confirm-Edge $history.edges $revised.node_id 'SUPERSEDES'              $first.node_id
    Confirm-Edge $history.edges $revised.node_id 'ATTRIBUTE_CONFLICTS_WITH' $first.node_id
    Confirm-Edge $history.edges $first.node_id   'SUPERSEDED_BY'           $revised.node_id
    Confirm-Edge $history.edges $first.node_id   'ATTRIBUTE_REPLACED_BY'   $revised.node_id
} finally {
    $actualPath = (Resolve-Path -LiteralPath $exampleDir.FullName).ProviderPath
    if ($actualPath -ne (Join-Path $tempParent $exampleName)) { throw 'Unexpected example directory.' }
    Remove-Item -LiteralPath $actualPath -Recurse -Force
}
