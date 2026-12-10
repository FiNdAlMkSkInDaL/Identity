# From the repository root, build with cargo build --locked --release -p identityd --target-dir target
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$identityd = Join-Path (Split-Path -Parent $PSScriptRoot) 'target\release\identityd.exe'
if (-not (Test-Path -LiteralPath $identityd -PathType Leaf)) {
    throw 'From the repository root, run cargo build --locked --release -p identityd --target-dir target.'
}

function Invoke-Delta([string[]]$Arguments, [string]$StandardInput) {
    if ($PSBoundParameters.ContainsKey('StandardInput')) {
        $OutputEncoding = [System.Text.UTF8Encoding]::new($false)
        $output = $StandardInput | & $identityd --root $workspace @Arguments
    } else {
        $output = & $identityd --root $workspace @Arguments
    }
    if ($LASTEXITCODE -ne 0) { throw "identityd $($Arguments[0]) exited with code $LASTEXITCODE." }
    ($output -join [Environment]::NewLine) | ConvertFrom-Json
}

function Set-ReviewDay([string]$Day) {
    @("review_day: $Day", 'cadence: weekly') | Set-Content -LiteralPath $schedule -Encoding UTF8
    'Updated the review schedule for Orchard Project.'
    Get-Content -LiteralPath $schedule -Encoding UTF8
}

function Get-ReviewedOutcome([string]$TaskOutput, [string]$ExpectedDay) {
    $preview = Invoke-Delta @('agent-delta-preview', '--source', 'example', '--stdin') $TaskOutput
    if ($preview.outcome_state -cne 'UPDATED' -or $preview.source -cne 'agent-delta:example' -or
        $preview.entities -cnotcontains 'Orchard Project' -or $preview.requires_review) {
        throw 'The preview did not identify the expected project update.'
    }
    $attributes = @{}
    foreach ($attribute in $preview.attributes) { $attributes[$attribute.key] = $attribute.value }
    if ($attributes.Count -ne 2 -or $attributes['review_day'] -cne $ExpectedDay -or $attributes['cadence'] -cne 'weekly') {
        throw "Preview did not extract review_day=$ExpectedDay and cadence=weekly as separate attributes."
    }
    # The weekday belongs in review_day. Only the project should participate in graph reconciliation.
    $preview.entities = @('Orchard Project')
    $json = $preview | ConvertTo-Json -Depth 5
    $validation = Invoke-Delta @('agent-delta-validate', '--candidate-json-stdin') $json
    if (-not $validation.valid) { throw 'The reviewed outcome failed validation.' }
    return $json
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
$schedule = Join-Path $exampleDir.FullName 'orchard-schedule.txt'
try {
    $taskOutput = (Set-ReviewDay 'Monday') -join [Environment]::NewLine
    $reviewedJson = Get-ReviewedOutcome $taskOutput 'Monday'
    Write-Output $reviewedJson
    if (Test-Path -LiteralPath $workspace) { throw 'Preview or validation created the ledger.' }
    Write-Output 'Validated the outcome of the local schedule update.'

    $commit = @('agent-delta-commit', '--json', '--candidate-json-stdin')
    $first = Invoke-Delta $commit $reviewedJson
    $retry = Invoke-Delta $commit $reviewedJson
    if ($first.write_status -ne 'created' -or $retry.write_status -ne 'existing' -or
        -not $first.node_id -or $retry.node_id -ne $first.node_id) {
        throw 'The retry did not return the existing node.'
    }
    Write-Output "Monday  $($first.write_status)   $($first.node_id)"
    Write-Output "Monday  $($retry.write_status)  $($retry.node_id)"

    $taskOutput = (Set-ReviewDay 'Tuesday') -join [Environment]::NewLine
    $revisedJson = Get-ReviewedOutcome $taskOutput 'Tuesday'
    $revised = Invoke-Delta $commit $revisedJson
    if ($revised.write_status -ne 'created' -or -not $revised.node_id -or $revised.node_id -eq $first.node_id) {
        throw 'The changed review day did not create a distinct node.'
    }
    Write-Output "Tuesday $($revised.write_status)   $($revised.node_id)"

    $originalNode = Invoke-Delta @('agent-delta-show', '--node-id', $first.node_id)
    $revisedNode = Invoke-Delta @('agent-delta-show', '--node-id', $revised.node_id)
    foreach ($node in @($originalNode, $revisedNode)) {
        $entities = @($node.entities)
        if ($entities.Count -ne 1 -or $entities[0] -cne 'Orchard Project') {
            throw 'The stored entities differ from the reviewed project.'
        }
    }
    if ($originalNode.delta_attributes.review_day -cne 'Monday' -or $revisedNode.delta_attributes.review_day -cne 'Tuesday' -or
        $originalNode.delta_attributes.cadence -cne 'weekly' -or $revisedNode.delta_attributes.cadence -cne 'weekly') {
        throw 'The stored attributes differ from the schedule updates.'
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
