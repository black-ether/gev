class Bookmark {
    [string]$Name
    [string]$Path
}

$Global:StorePath = "$env:USERPROFILE\bookmarks.json"
$script:counter = 0
$Retries = 3

function Add-Bookmark {
    param($Name, $Path)
    $entry = "$Name -> $Path"
    $script:counter += 1
    return $entry
}

function Get-Bookmark {
    return $Global:StorePath
}
