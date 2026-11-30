# Sample PowerShell fixture for rrg tier-2 tests.
# Covers a param block, a function, a switch with cases, an
# if/elseif/else chain, try/catch, a here-string, and both comment forms.
<#
.SYNOPSIS
  Greet somebody by name.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$Name,

    [Parameter(Mandatory = $false)]
    [switch]$Loud
)

function Get-Greeting {
    param([string]$Who)
    if ($Loud) {
        return "HELLO, $Who!"
    } elseif ($Who -eq "World") {
        return "Hello, World."
    } else {
        return "Hello, $Who."
    }
}

$text = @"
A here-string holding braces { } and more } text.
"@

switch ($Name) {
    'add' {
        $greeting = Get-Greeting -Who $Name
    }
    'list' {
        Write-Host $greeting
    }
    default {
        throw "unknown command: $Name"
    }
}

try {
    Get-Greeting -Who $Name
} catch {
    Write-Error $_
}
