<#
  File: PowerPath.ps1
  Purpose: A script for managing command and path bookmarks with conditional execution in PowerShell.

  Copyright 2025 Black-Ether (JoJo)

  Licensed under the Apache License, Version 2.0 (the "License");
  you may not use this file except in compliance with the License.
  You may obtain a copy of the License at

        http://www.apache.org/licenses/LICENSE-2.0

  Unless required by applicable law or agreed to in writing, software
  distributed under the License is distributed on an "AS IS" BASIS,
  WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
  See the License for the specific language governing permissions and
  limitations under the License.
#>
#T1|0.1 Parameter Definition
[CmdletBinding(DefaultParameterSetName = 'Default')]
param(
    # --- Command Parameter ---
    [Parameter(Mandatory = $true, Position = 0, ParameterSetName = 'AddDefault')]
    [Parameter(Mandatory = $true, Position = 0, ParameterSetName = 'AddWithName')]
    [Parameter(Mandatory = $true, Position = 0, ParameterSetName = 'AddCommand')]
    [Parameter(Mandatory = $true, Position = 0, ParameterSetName = 'List')]
    [Parameter(Mandatory = $true, Position = 0, ParameterSetName = 'Remove')]
    [Parameter(Mandatory = $true, Position = 0, ParameterSetName = 'Rename')]
    [Parameter(Mandatory = $true, Position = 0, ParameterSetName = 'RunCommand')]
    [Parameter(Mandatory = $true, Position = 0, ParameterSetName = 'Set')]
    [Parameter(Mandatory = $false, Position = 0, ParameterSetName = 'Default')]
    [ValidateSet('Add', 'List', 'Remove', 'Rename','Run','Set', 'Help', 'ls', IgnoreCase = $true)]
    [string]$Command,

    # --- Add/Set Command ---
    [Parameter(Mandatory = $false, Position = 1, ParameterSetName = 'AddDefault')]
    [Parameter(Mandatory = $true, Position = 1, ParameterSetName = 'AddWithName')][Alias('p')]
    [string]$Path = $PWD.Path,

    [Parameter(Mandatory = $true, ParameterSetName = 'Set')]
    [Parameter(Mandatory = $true, Position = 2, ParameterSetName = 'AddWithName')]
    [Parameter(Mandatory = $true, ParameterSetName = 'AddCommand')] [Alias("N")][string]$Name,

    [Parameter(Mandatory = $true, ParameterSetName = 'AddCommand')][Alias('c')][scriptblock]$CommandScript,

    [Parameter(Mandatory = $false, ParameterSetName = 'AddCommand')]
    [Parameter(Mandatory = $false, ParameterSetName = 'AddDefault')]
    [Parameter(Mandatory = $false, ParameterSetName = 'AddWithName')]
    [Parameter(Mandatory = $false, ParameterSetName = 'Set')][Alias('g')][string]$Group,

    # --- Rename/Remove Command ---
    [Parameter(Mandatory = $true, Position = 1, ParameterSetName = 'Remove')]
    [Parameter(Mandatory = $true, Position = 1, ParameterSetName = 'Rename')][int]$Index,
    [Parameter(Mandatory = $true, Position = 2, ParameterSetName = 'Rename')][string]$NewName,

    # --- List Command ---
    [Parameter(Mandatory = $false, ParameterSetName = 'List')][Alias('a')][switch]$All,
    [Parameter(Mandatory = $false, ParameterSetName = 'List')][Alias('lc')][switch]$ListCommands,
    [Parameter(Mandatory = $false, ParameterSetName = 'List')][Alias('cg')][string]$CommandGroupFilter,
    [Parameter(Mandatory = $false, ParameterSetName = 'List')][ValidateSet(1, 2, 3)][int]$ColorMode,
    [Alias('s')][switch]$ShowSize,

     # --- Run Command ---
     [Parameter(Mandatory = $false, ParameterSetName = 'RunCommand')][ValidateNotNullOrEmpty()][Alias('cmd')]
     [string[]]$CmdListName, 

     [Parameter(Mandatory = $false, ParameterSetName = 'RunCommand')][Alias('b')][switch]$BreakOnError,
     [Parameter(Mandatory = $false, ParameterSetName = 'RunCommand')][switch]$Strict,
     [Parameter(Mandatory = $false, ParameterSetName = 'RunCommand')][Alias('pll')][switch]$Parallel,
     [Parameter(Mandatory = $false, ParameterSetName = 'RunCommand')][Alias('gva')][switch]$GlobalVariableAccess,
     [Parameter(Mandatory = $false, ParameterSetName = 'RunCommand')][Alias('i')][int]$RunTimeIteration,
     [Parameter(Mandatory = $true, ParameterSetName = 'Set')][AllowEmptyString()][Alias('when')][string]$Condition,

    # --- Help Command ---
    [Parameter(Mandatory = $true, ParameterSetName = 'HelpSwitch')][Alias('h')][switch]$Help,

    # --- Remaining Arguments ---
    [Parameter(ValueFromRemainingArguments = $true)][string[]]$RemainingArgs
)

Write-Debug "DEBUG Post-Param: Set=[$($PSCmdlet.ParameterSetName)]"
Write-Debug "DEBUG Post-Param: Name Bound?=[$($PSBoundParameters.ContainsKey('Name'))], Value=[$Name]"
Write-Debug "DEBUG Post-Param: CommandScript Bound?=[$($PSBoundParameters.ContainsKey('CommandScript'))], IsNull?=[$($null -eq $CommandScript)]"

#region T1|0.2 Initial Setup

#1. Import required modules
$helpModuleDir = Join-Path -Path $PSScriptRoot -ChildPath 'Lib\help'
$helpModulePath = Join-Path -Path $helpModuleDir -ChildPath 'PP.Help.psm1'
$executionModuleDir = Join-Path -Path $PSScriptRoot -ChildPath 'Lib\PowerPath'
$executionModulePath = Join-Path -Path $executionModuleDir -ChildPath 'PP.Execution.psm1'
Import-Module -Name $helpModulePath -Force -ErrorAction Continue
Import-Module -Name $executionModulePath -Force -Scope Global -ErrorAction Stop

#2. Initialize global and script variables
. (Join-Path -Path $PSScriptRoot -ChildPath 'pp_globals.ps1')
$global:powerpathMappings = Get-PowerPathMappings
# Phase 5: once-per-session validated backups of the command data files.
# The loader normally snapshots at shell startup; this covers sessions where
# the loader did not run (stale loader). File copies only - no behaviour change.
if (Test-Path $Global:PowerPath_CommandDataDir) {
    Get-ChildItem -Path $Global:PowerPath_CommandDataDir -Filter 'pp_*.csv' -File -ErrorAction SilentlyContinue | ForEach-Object {
        Invoke-PowerPathSessionBackup -FilePath $_.FullName -Kind 'Commands'
    }
}
$script:StopPPRun = $false

#endregion

#region T1|0.3 Configuration

#0.1| Set Configuration Variables
$configFileName = "pp_settings.json"
$scriptConfPath = Join-Path -Path $PSScriptRoot -ChildPath ".config"
$scriptConfPath = Join-Path -Path $scriptConfPath -ChildPath $configFileName
$currentDirConfPath = Join-Path -Path $PWD -ChildPath ".config"
$currentDirConfPath = Join-Path -Path $currentDirConfPath -ChildPath $configFileName
$powerpathConfig = $null

#0.2 Check for Configuration File |(Validation)
$configFilePath = if (Test-Path $scriptConfPath) {
    $scriptConfPath
} elseif (Test-Path $currentDirConfPath) {
    $currentDirConfPath
} else {
    Write-Warning "Configuration file '$configFileName' not found in script dir or current dir .config subfolder."
    $null
}
#Prepare Default Configuration Object |(Setup)#Config
$defaultConfig = [PSCustomObject]@{
    ColorMode    = 1
    DisplayPath  = $true
    SimpleColors = [PSCustomObject]@{ EvenRow = '30;106'; OddRow = '7;30;46' }
    AdvancedColors = [PSCustomObject]@{
        EvenRow = [PSCustomObject]@{ Index = '1;41'; Name = '30;1;43'; Size = '44;90'; Path = '44;90' }
        OddRow  = [PSCustomObject]@{ Index = '1;101'; Name = '30;1;103'; Size = '90;104'; Path = '90;104' }
    }
}
#0.3| Set Configuration
if ($configFilePath -and (Test-Path $configFilePath)) {
    try {
        #4.1 Set Configuration from file
        $powerpathConfig = Get-Content -Raw -Path $configFilePath | ConvertFrom-Json -ErrorAction Stop #(#Config)
        Write-Debug "Loaded configuration from: $configFilePath"
        #4.1 Handle Missing Properties (#ErrorHandling)
        if (-not $powerpathConfig.PSObject.Properties.Name.Contains('DisplayPath')) {
            Write-Verbose "Configuration file '$configFilePath' is missing 'DisplayPath'. Using default $($defaultConfig.DisplayPath)."
            $powerpathConfig | Add-Member -MemberType NoteProperty -Name 'DisplayPath' -Value $defaultConfig.DisplayPath
        }
        #4.2 Fallback to Default Configuration @Fallback
    } catch {
        Write-Warning "Error reading or parsing configuration file '$configFilePath': $_. Using default configuration."
        $powerpathConfig = $defaultConfig
    }
}
#endregion

#region T1|1 Parameter Handling
if ($PSCmdlet.ParameterSetName -eq 'HelpSwitch') {
    if ($RemainingArgs -and $RemainingArgs[0] -eq 'web') {
        Start-Process 'https://github.com/black-ether'
        exit
    } else {
        Show-Help
        exit
    }
}
if ($PSCmdlet.ParameterSetName -eq 'Default' -and -not $PSBoundParameters.ContainsKey('Command')) {
    Show-MinimalHelp
    exit
}
if ($PSBoundParameters.ContainsKey('Command') -and $Command -eq 'ls') {
    $Command = 'List'
}
if ($Command -eq 'Add' -and $PSCmdlet.ParameterSetName -eq 'AddCommand') {
    if (-not (Test-Path $Global:PowerPath_CommandDataDir)) {
        try {
            Write-Verbose "Creating data directory: $Global:PowerPath_CommandDataDir"
            New-Item -Path $Global:PowerPath_CommandDataDir -ItemType Directory -Force -ErrorAction Stop | Out-Null
        } catch {
            Write-Error "Failed create directory '$Global:PowerPath_CommandDataDir'. Error: $($_.Exception.Message)"
            exit 1 
        }
    }
}
if (($Command -in 'add', 'remove', 'rename') -and (-not ($env:PP_IS_NESTED_RUN -eq 'true'))) {
    Write-Verbose "Updating loader script for $Command"
    Update-PowerPathLoaderScript -StorageDirParam $Global:PowerPath_StorageDir -LoaderScriptPathParam $Global:PowerPath_LoaderScriptPath
}
#endregion

#T1|2 Main Command Processing
switch ($Command.ToLower()) {
    'add' {
        Write-Debug "DEBUG: Add command detected. Set: $($PSCmdlet.ParameterSetName)"
        Write-Debug "DEBUG Enter-Add-Block: Set=[$($PSCmdlet.ParameterSetName)]"
        Write-Debug "DEBUG Enter-Add-Block: Name IsNull?=[$($null -eq $Name)], Value=[$Name]"
        Write-Debug "DEBUG Enter-Add-Block: CommandScript IsNull?=[$($null -eq $CommandScript)]"
        #region [T2|A. ADD COMMAND]

        $resolvedPathToAdd = $null
        $customNameToStore = ''
        $isReinterpretingPathAsName = $false
        #region T2-)H1Aa-) Command Adding Logic
        if ($PSCmdlet.ParameterSetName -eq 'AddCommand') {
            #0 Initialize variables
            $commandVarName = $Name
            $commandScriptBlock = $CommandScript
            #a| Create Global Command Variable |Execution
            try {
                Write-Debug "DEBUG Add-Try: Attempting Set-Variable with Name='$commandVarName'"
                if ($null -ne $commandScriptBlock ) { Write-Debug "DEBUG Add-Try: commandScriptBlock type = $($commandScriptBlock.GetType().Name)" } else { Write-Error "commandScriptBlock is NULL before Set-Variable!"}
                Set-Variable -Name $commandVarName -Value $commandScriptBlock -Scope Global -Force -Option AllScope -Description 'PowerPathCommandVar' -ErrorAction Stop
                Write-Host "Successfully created global variable '$commandVarName'."
            } catch {
                Write-Error "Failed to create global variable '$commandVarName'. Error: $($_.Exception.Message)"
                break 
            }
            #b| Save Command Script Definition to File
            try {
                #1| Determine target command file path
                $targetCommandFile = $null
                $groupNameForMsg = $null
                if ($PSBoundParameters.ContainsKey('Group')) {
                    $groupNameForMsg = $Group
                    $targetCommandFile = Join-Path $Global:PowerPath_CommandDataDir "pp_commands_$($Group.ToLower()).csv"
                } else {
                    $targetCommandFile = $Global:PowerPath_DefaultCommandFile
                }
                Write-Debug "Target command file: $targetCommandFile"

                # Phase 5 guard parity (Command WS3): refuse to modify a damaged
                # command file, exactly as the path side does - before any write
                # and before any 'Saved' claim. Missing/Empty/Valid files pass
                # silently (a missing commands file is a normal first-run state).
                if (-not (Assert-PowerPathFileWritable -FilePath $targetCommandFile -Kind 'Commands')) { break }

                #2| Prepare command record object (Index starts at 0 temporarily)
                $commandContentString = $commandScriptBlock.ToString()
                $commandRecord = [PSCustomObject]@{
                    Index           = 0
                    CommandScript   = $commandContentString
                    CustomName      = $commandVarName
                }

                #3| Write record to CSV
                $fileExists = Test-Path $targetCommandFile
                $wasOverwrite = $false # Moved initialization outside try/catch

                if (-not $fileExists) {
                    #3.1| Create new file if it doesn't exist
                    Write-Verbose "Command file '$targetCommandFile' not found, creating with headers."
                    $commandRecord.Index = 1
                    if (-not (Test-Path $Global:PowerPath_CommandDataDir)) { New-Item -Path $Global:PowerPath_CommandDataDir -ItemType Directory -Force | Out-Null }
                    # Atomic save (Phase 5 mechanism, Command WS3): export to a
                    # temp file in the same directory, then swap into place.
                    $tempCommandFile = New-PowerPathTempPath -TargetPath $targetCommandFile
                    try {
                        @($commandRecord) | Export-Csv -Path $tempCommandFile -NoTypeInformation -Encoding UTF8 -Delimiter ',' -Force -ErrorAction Stop
                        Complete-PowerPathAtomicSwap -TempPath $tempCommandFile -TargetPath $targetCommandFile
                    } catch {
                        Remove-Item -LiteralPath $tempCommandFile -Force -ErrorAction SilentlyContinue
                        throw
                    }

                } else {
                    #3.1| Read existing data
                    Write-Verbose "Command file '$targetCommandFile' exists. Checking for existing command '$($commandRecord.CustomName)'..."
                    try {
                        $existingData = Import-Csv -Path $targetCommandFile -ErrorAction Stop
                        $foundIndex = -1
                        for ($i = 0; $i -lt $existingData.Count; $i++) {
                            if ($existingData[$i].CustomName -eq $commandRecord.CustomName) {
                                $foundIndex = $i
                                break
                            }
                        }
                        #3.2 Overwrite existing
                        if ($foundIndex -ge 0) {
                            Write-Verbose "Found existing command '$($commandRecord.CustomName)' at array index $foundIndex. Overwriting."
                            $originalIndex = if ($existingData[$foundIndex].PSObject.Properties.Name -contains 'Index') { $existingData[$foundIndex].Index } else { 0 } # Default to 0 if somehow missing
                            $existingData[$foundIndex].CommandScript = $commandRecord.CommandScript
                            if ($existingData[$foundIndex].PSObject.Properties.Name -contains 'Index') {
                                $existingData[$foundIndex].Index = $originalIndex
                            } else {
                                $existingData[$foundIndex] | Add-Member -MemberType NoteProperty -Name 'Index' -Value $originalIndex -Force
                            }
                            # Atomic save (Phase 5 mechanism, Command WS3): export
                            # to a temp file in the same directory, then swap.
                            $tempCommandFile = New-PowerPathTempPath -TargetPath $targetCommandFile
                            try {
                                $existingData | Export-Csv -Path $tempCommandFile -NoTypeInformation -Encoding UTF8 -Delimiter ',' -Force -ErrorAction Stop
                                Complete-PowerPathAtomicSwap -TempPath $tempCommandFile -TargetPath $targetCommandFile
                            } catch {
                                Remove-Item -LiteralPath $tempCommandFile -Force -ErrorAction SilentlyContinue
                                throw
                            }
                            $wasOverwrite = $true # Set flag here
                        }
                        #3.3 Append new
                        else {
                            Write-Verbose "Command '$($commandRecord.CustomName)' not found. Appending."
                            $maxIndex = 0
                            foreach ($item in $existingData) {
                                if ($item.PSObject.Properties.Name -contains 'Index' -and $item.Index -match '^\d+$') {
                                    $currentIndex = [int]$item.Index
                                    if ($currentIndex -gt $maxIndex) { $maxIndex = $currentIndex }
                                }
                            }
                            $newIndex = $maxIndex + 1
                            $commandRecord.Index = $newIndex
                            # Atomic save (Phase 5 mechanism, Command WS3): copy the
                            # current file to a temp file in the same directory,
                            # append to the copy (byte-identical to appending to
                            # the original), then swap it into place.
                            $tempCommandFile = New-PowerPathTempPath -TargetPath $targetCommandFile
                            try {
                                Copy-Item -LiteralPath $targetCommandFile -Destination $tempCommandFile -Force -ErrorAction Stop
                                $commandRecord | Export-Csv -Path $tempCommandFile -NoTypeInformation -Encoding UTF8 -Delimiter ',' -Append -Force -ErrorAction Stop
                                Complete-PowerPathAtomicSwap -TempPath $tempCommandFile -TargetPath $targetCommandFile
                            } catch {
                                Remove-Item -LiteralPath $tempCommandFile -Force -ErrorAction SilentlyContinue
                                throw
                            }
                        }
                    }
                    #3.e (#ErrorHandling)
                    catch {
                        Write-Error "Failed to read or update command file '$targetCommandFile' when checking for duplicates. Error: $($_.Exception.Message)"
                        throw $_
                    }
                } # End if/else fileExists
                #4| Report save result (masking path)
                $groupMsg = if ($groupNameForMsg) { " to group '$groupNameForMsg'" } else { "" }
                $userHome = ''
                try { $userHome = [Environment]::GetFolderPath('UserProfile') } catch {}
                $maskedFile = $targetCommandFile
                if (-not [string]::IsNullOrEmpty($userHome)) {
                    $maskedFile = $targetCommandFile -replace [regex]::Escape($userHome), "~"
                }
                $actionVerb = if ($wasOverwrite) { "Overwritten" } else { "Saved" }
                Write-Host "Command '$commandVarName' $actionVerb$groupMsg (File: '$maskedFile')."
            } catch {
                Write-Error "Failed to save command '$commandVarName' to file '$targetCommandFile'. Error: $($_.Exception.Message)"
            }
        #endregion
        #region Ab: Add Path Mapping (via -Path and optionally -Name/-Group) (Execution)
        } elseif ($PSCmdlet.ParameterSetName -eq 'Default' -or $PSCmdlet.ParameterSetName -eq 'AddDefault' -or $PSCmdlet.ParameterSetName -eq 'AddWithName') {

            #region (a1) Determine/Validate Path and Custom Name (Setup/Validation)
            # 1. Check for special case: Argument might be a custom name for the current directory.
            if ($PSCmdlet.ParameterSetName -eq 'AddDefault' -and
                $PSBoundParameters.ContainsKey('Path') -and
                $Path -ne $PWD.Path -and # Provided path is not literally the current dir path string
                -not (Test-Path -LiteralPath $Path -ErrorAction SilentlyContinue) -and # Provided path does not exist
                (Test-IsValidVariableName -Name $Path) ) { # Provided path looks like a valid variable name
                # 1.1 Set flags, use argument as name, CWD as path, validate name.
                Write-Debug "Reinterpreting provided argument '$Path' as custom name for current directory (Group: '$Group')."
                $isReinterpretingPathAsName = $true
                $customNameToStore = $Path
                $resolvedPathToAdd = $PWD.Path
                if (-not (Test-IsValidVariableName -Name $customNameToStore)) {
                    Write-Error "Invalid custom name derived from argument: '$customNameToStore'."
                    break # Exit 'add' command
                }
            } else {
                # 2. Standard path/name determination.
                $isReinterpretingPathAsName = $false
                # 2.1 Determine custom name (explicit from -Name or empty).
                 Write-Verbose "DEBUG: About to check name. ParameterSet is '$($PSCmdlet.ParameterSetName)'"
                 if ($PSCmdlet.ParameterSetName -eq 'AddWithName') {
                     if (-not (Test-IsValidVariableName -Name $Name)) {
                         Write-Error "Invalid custom name provided: '$Name'. Names must start with a letter or underscore..."
                         break # Exit 'add' command
                     }
                     $customNameToStore = $Name
                     Write-Debug "Using Custom Name '$customNameToStore' from parameter (AddWithName set)."
                 } elseif ($PSCmdlet.ParameterSetName -eq 'AddDefault' -or $PSCmdlet.ParameterSetName -eq 'Default') {
                     $customNameToStore = '' # Default is no custom name
                     Write-Debug "No custom name expected for $($PSCmdlet.ParameterSetName) set."
                 } else { # Should not be reachable due to elseif condition
                      Write-Warning "Unexpected parameter set '$($PSCmdlet.ParameterSetName)' within path name determination."
                      $customNameToStore = ''
                 }
                # 2.2 Resolve and validate the provided path argument.
                try {
                    $resolvedPathToAdd = (Resolve-Path -LiteralPath $Path -ErrorAction Stop).ProviderPath
                    if (-not (Test-Path -LiteralPath $resolvedPathToAdd)) { # Check existence after resolving symlinks etc.
                        Write-Error "Resolved path '$resolvedPathToAdd' does not exist or is not accessible."; break # Exit 'add' command
                    }
                } catch { # Handle path resolution errors
                    Write-Error "Failed to resolve path: '$Path'"
                    Write-Debug "Add Command Error: $($_.Exception.Message)"
                    break # Exit 'add' command
                }
            }
            #endregion (a1) Determine/Validate Path and Custom Name (Setup/Validation)

            # Phase 5 (E4-17): normalise the resolved path once - trim trailing
            # directory separators except at a root - so storage, messages and the
            # dedup comparison all use one canonical form ('dirx/' and 'dirx' are
            # the same bookmark). Roots keep their separator: '/', '\', a drive
            # root like 'C:\', and a UNC share root '\\server\share\'.
            if (-not [string]::IsNullOrEmpty($resolvedPathToAdd)) {
                $ppNormalized = $resolvedPathToAdd
                while ($ppNormalized.Length -gt 1 -and ($ppNormalized.EndsWith('/') -or $ppNormalized.EndsWith('\'))) {
                    $ppTrimmed = $ppNormalized.Substring(0, $ppNormalized.Length - 1)
                    if ($ppTrimmed -match '^[A-Za-z]:$') { break }
                    if ($ppTrimmed -match '^\\\\[^\\]+\\[^\\]+$') { break }
                    if ($ppTrimmed -eq '') { break }
                    $ppNormalized = $ppTrimmed
                }
                $resolvedPathToAdd = $ppNormalized
            }

            #region (b1) Check for Potential Variable Name Conflicts (Validation)
            # 1. Determine the variable name PowerPath would generate for this path/name combination.
            $potentialVarNameInfo = Get-PowerPathVariableInfo -Path $resolvedPathToAdd -PathIndex 999 -CustomName $customNameToStore # Dummy index
            $potentialVarName = $potentialVarNameInfo.Name
            # 2. Warn if this name conflicts with existing environment or global PowerShell variables.
            if ($potentialVarName) {
                $envVarExists = $null -ne [Environment]::GetEnvironmentVariable($potentialVarName)
                $psVarExists = Get-Variable -Name $potentialVarName -Scope Global -ErrorAction SilentlyContinue
                if ($envVarExists -or $psVarExists) {
                    Write-Warning "The intended variable name '$potentialVarName' (derived from path or custom name) might conflict with an existing environment or PowerShell variable. This could cause issues."
                }
                # Restart-divergence warning (Phase 3): in-session, this bookmark variable
                # is set even when an environment variable of the same name exists, but the
                # loader (pp_loader.ps1) SKIPS such a bookmark at startup. State the actual
                # post-restart outcome instead of leaving the divergence silent. The
                # index-fallback name is exempt: the 999 above is a dummy index, so the
                # real fallback name is not the one checked here.
                if ($envVarExists -and $potentialVarNameInfo.Type -ne 'Index') {
                    Write-Warning "An environment variable named '$potentialVarName' exists. After a restart, the PowerPath loader will skip this bookmark while that environment variable exists, so '`$$potentialVarName' will not be set to '$resolvedPathToAdd' in new sessions."
                }
            }
            #endregion (b1) Check for Potential Variable Name Conflicts (Validation)

            #region (c1) Load or Initialize Mappings List (Setup)
            # 1. Determine the target data file path (group-specific or default).
            if ($PSBoundParameters.ContainsKey('Group')) {
                $targetDataFile = Join-Path $Global:PowerPath_StorageDir "pp_list_$($Group.ToLower()).csv"
                # Load fresh for the specific group
                $mappings = [System.Collections.Generic.List[object]]@(Get-PowerPathMappings -FilePath $targetDataFile)
            } else {
                $targetDataFile = $Global:PowerPath_DataFile
                # Use pre-loaded global mappings if available, otherwise initialize
                if ($null -eq $global:powerpathMappings) {
                    $global:powerpathMappings = [System.Collections.Generic.List[object]]::new()
                }
                # Ensure local $mappings variable reflects the correct list (global or freshly loaded if global was null)
                $mappings = [System.Collections.Generic.List[object]]@(Get-PowerPathMappings -FilePath $targetDataFile)
            }
            # 2. Ensure $mappings is a valid, initialized List object.
            if (-not $mappings) { $mappings = [System.Collections.Generic.List[object]]::new() }
            if (-not ($mappings -is [System.Collections.Generic.List[object]])) {
                 $mappings = [System.Collections.Generic.List[object]]@($mappings) # Convert array if necessary
            }
            # Phase 5 (E4-04): refuse to overwrite a damaged data file. The
            # damaged file is preserved aside and the refusal names the newest
            # good backup; nothing is modified.
            if (-not (Assert-PowerPathFileWritable -FilePath $targetDataFile)) { break }
            #endregion (c1) Load or Initialize Mappings List (Setup)

            #region (d1) Check for Existing Mapping (Validation)
            # 1. Find if the resolved path already exists in the mappings list.
            $existingMappingIndex = $mappings.FindIndex({ param($mappingItem) $mappingItem.Path -eq $resolvedPathToAdd })
            #endregion (d1) Check for Existing Mapping (Validation)

            #region (e1) Add New Path Mapping (if not existing) (Execution)
            if ($existingMappingIndex -eq -1) {
                # 1. Attempt to add the new path, re-index, and save the list.
                try {
                    # 1.1 Add new mapping object to the list (Setup).
                    $mappings.Add([PSCustomObject]@{
                        Index       = 0 # Placeholder, will be set during re-indexing
                        Path        = $resolvedPathToAdd
                        CustomName  = $customNameToStore
                    })

                    # 1.2 Re-index mappings list after sorting (Execution).
                    $reindexedMappings = [System.Collections.Generic.List[object]]::new()
                    $currentIndex = 1
                    # Sort by Path to ensure stable indexing
                    foreach ($mapping in ($mappings | Sort-Object Path)) {
                        $reindexedMappings.Add([PSCustomObject]@{
                            Index       = $currentIndex
                            Path        = $mapping.Path
                            CustomName  = $mapping.CustomName
                        })
                        $currentIndex++
                    }

                    # 1.3 Save updated mappings list to file (Execution).
                    Set-PowerPathList -reindexedMappings $reindexedMappings -targetDataFile $targetDataFile -Group:$PSBoundParameters.ContainsKey('Group')

                    # 1.4 Report successful addition (masking paths) (Egress).
                    $groupMsg = if ($PSBoundParameters.ContainsKey('Group')) { " to group '$Group'" } else { " to your saved paths" }
                    $pathDesc = if ($isReinterpretingPathAsName) { "(Current Directory)" } else {
                        $userHome = [Environment]::GetFolderPath('UserProfile')
                        $maskedPath = if (-not [string]::IsNullOrEmpty($userHome)) { $resolvedPathToAdd -replace [regex]::Escape($userHome), "~" } else { $resolvedPathToAdd }
                        "'$maskedPath'"
                    }
                    $nameMsg = if ($customNameToStore) { " with name '$customNameToStore'" } else { "" }
                    $userHomeForFile = [Environment]::GetFolderPath('UserProfile')
                    $fileMsgBase = if ($PSBoundParameters.ContainsKey('Group')) { $targetDataFile } else { $Global:PowerPath_DataFile }
                    $maskedFile = if (-not [string]::IsNullOrEmpty($userHomeForFile)) { $fileMsgBase -replace [regex]::Escape($userHomeForFile), "~" } else { $fileMsgBase }
                    Write-Host "Added: $pathDesc$nameMsg$groupMsg (File: '$maskedFile')"

                # 1.5 Handle errors during add/save process (Error Handling).
                } catch {
                    Write-Error "Failed to add path '$resolvedPathToAdd' to '$targetDataFile'. Error: $($_.Exception.Message)"
                     if ($_.Exception.InnerException) { Write-Error "[Inner Exception] $($_.Exception.InnerException.Message)" }
                }
            #endregion (e1) Add New Path Mapping (if not existing) (Execution)

            #region (f1) Handle Existing Path Mapping (if existing) (Execution/Validation)
            } else {
                # 1. Path already exists. Check if name needs updating or just warn.
                $existingMapping = $mappings[$existingMappingIndex]
                # 1.1 Determine warning message components (Setup).
                $groupMsg = if ($PSBoundParameters.ContainsKey('Group')) { "group '$Group'" } else { 'default storage' }
                $warningMessageBase = "Path '$resolvedPathToAdd'"
                if ($isReinterpretingPathAsName) { $warningMessageBase += " (Current Directory)" }
                $warningMessage = "$warningMessageBase already exists in $groupMsg."

                # 1.2 Check if name update is required (Validation).
                $nameProvided = $PSBoundParameters.ContainsKey('Name') -or $isReinterpretingPathAsName # Was a name specified or implied?
                if ($nameProvided -and $existingMapping.CustomName -ne $customNameToStore) {
                    # 1.3 If update needed: Modify mapping, re-index, and save list (Execution).
                    Write-Warning "$warningMessage Updating assigned name to '$customNameToStore'."
                    $existingMapping.CustomName = $customNameToStore # Update the name in the existing object

                    # Re-index needed to maintain sorted order consistency, even if only name changed
                    $reindexedMappings = [System.Collections.Generic.List[object]]::new()
                    $currentIndex = 1
                    foreach ($mapping in ($mappings | Sort-Object Path)) {
                        $reindexedMappings.Add([PSCustomObject]@{
                            Index       = $currentIndex
                            Path        = $mapping.Path
                            CustomName  = $mapping.CustomName
                        })
                        $currentIndex++
                    }
                    # Save the updated list
                    Set-PowerPathList -reindexedMappings $reindexedMappings -targetDataFile $targetDataFile -Group:$PSBoundParameters.ContainsKey('Group')
                } else {
                    # 1.4 If no update needed: Display warning only (Egress).
                    Write-Warning $warningMessage
                }
            }
            #endregion (f1) Handle Existing Path Mapping (if existing) (Execution/Validation)

        #endregion ADD CASE

        # Mode: Handle Unrecognized Parameter Set (Error Handling)
        } else {
            Write-Warning "Unrecognized parameter set for 'Add' command: $($PSCmdlet.ParameterSetName)"
        }
        break
    #endregion i. ADD COMMAND
    } 
    'list' {
        #region B LIST COMMAND
        Write-Debug "DEBUG: List command detected. Set: $($PSCmdlet.ParameterSetName)"
        if ($ListCommands) {
        # This block determines WHICH files to process and puts them in $filesToProcess
        [System.Collections.Generic.List[System.IO.FileInfo]]$filesToProcess = @() # Use a list to hold FileInfo objects

        if ($PSBoundParameters.ContainsKey('CommandGroupFilter')) {
            # --- Handle -cg parameter: Find the SPECIFIC group file ---
            $groupToList = $CommandGroupFilter.ToLower()
            $specificFile = Join-Path $Global:PowerPath_CommandDataDir "pp_commands_$($groupToList).csv"
            # Write-Host "Processing Group: $CommandGroupFilter" -ForegroundColor Green
            # Try to get the specific file object
            try {
                 $fileInfo = Get-Item -Path $specificFile -ErrorAction Stop
                 if ($fileInfo -is [System.IO.FileInfo]) {
                     $filesToProcess.Add($fileInfo) # Add the SINGLE file object
                     Write-Debug "Targeting specific file: $($fileInfo.FullName)"
                 }
            } catch {
                 # Handle case where the specific group file doesn't exist
                 Write-Host "Command file for group '$CommandGroupFilter' not found or inaccessible: '$specificFile'" -ForegroundColor Yellow
                 $global:LastListedPaths = $null
                 $global:PowerPathLastListedSourceFile = $null
                 $global:LastListSource = $null
                 break # Exit list command
            }
        } else {
            if ($All) { # <<--- Check if the -a / -All flag is present
                # --- Find ALL *.csv files (Original behavior restored by -a) ---
                Write-Debug "Listing commands from ALL files in '$Global:PowerPath_CommandDataDir' due to -All flag."
                $foundFiles = @(Get-ChildItem -Path $Global:PowerPath_CommandDataDir -Filter *.csv -File -ErrorAction SilentlyContinue)

                if ($null -eq $foundFiles -or $foundFiles.Count -eq 0) {
                    Write-Host "No command files (*.csv) found in '$Global:PowerPath_CommandDataDir'." -ForegroundColor Yellow
                    $global:LastListedPaths = $null; $global:PowerPathLastListedSourceFile = $null; $global:LastListSource = $null
                    break # Exit list command
                }

                # Add all found FileInfo objects to the list
                foreach ($fileItem in $foundFiles) { # Use different loop variable name
                    if ($fileItem -is [System.IO.FileInfo]) {
                        $filesToProcess.Add($fileItem)
                    } else {
                        Write-Warning "Get-ChildItem potentially returned a non-FileInfo object: $($fileItem.GetType().FullName). Skipping item."
                    }
                }
                Write-Debug "Found $($filesToProcess.Count) potential command files (All)."

            } else {
                # --- Find ONLY the default command file (New default behavior when -a is NOT used) ---
                # This is the 'minimal change' code from the previous step
                Write-Debug "Listing commands from default file: $Global:PowerPath_DefaultCommandFile"
                $defaultFilePath = $Global:PowerPath_DefaultCommandFile # Assume variable is set

                if (-not ([string]::IsNullOrWhiteSpace($defaultFilePath))) {
                    $defaultFileInfo = Get-Item -Path $defaultFilePath -ErrorAction SilentlyContinue
                    if ($null -eq $defaultFileInfo) {
                        Write-Host "Default command file not found or inaccessible: '$defaultFilePath'" -ForegroundColor Yellow
                        $global:LastListedPaths = $null; $global:PowerPathLastListedSourceFile = $null; $global:LastListSource = $null; break
                    }
                    if ($defaultFileInfo -is [System.IO.FileInfo]) {
                        $filesToProcess.Add($defaultFileInfo)
                        Write-Debug "Found 1 default command file to process."
                    } else {
                         Write-Host "The default command path '$($defaultFileInfo.FullName)' is not a file." -ForegroundColor Yellow
                         $global:LastListedPaths = $null; $global:PowerPathLastListedSourceFile = $null; $global:LastListSource = $null; break
                    }
                } else {
                     Write-Host "The global variable `$Global:PowerPath_DefaultCommandFile` is not defined or is empty. Cannot list default commands." -ForegroundColor Yellow
                     $global:LastListedPaths = $null; $global:PowerPathLastListedSourceFile = $null; $global:LastListSource = $null; break
                }
            }
        }
        if ($filesToProcess.Count -eq 0) {
            # This can happen if -cg group file not found, or if default file not found/set, or if -a used but no CSVs exist.
            Write-Debug "No command files were ultimately identified for processing. Exiting."
            # Globals should already be cleared in the specific error paths above that lead here.
            break # Exit list command cleanly
       }
           
       
        $processedCommandData = [System.Collections.Generic.List[object]]::new()
        $currentIndex = 1
        $processedFilePaths = [System.Collections.Generic.List[string]]::new() # Keep track of successfully processed files

        # Loop through all the files identified earlier (either all CSVs or just the specific group CSV)
        foreach ($fileInfo in $filesToProcess) {
            $currentFilePath = $fileInfo.FullName
            Write-Debug "Attempting to process file: $currentFilePath"

            # Skip empty files before trying to import to avoid errors
            if ($fileInfo.Length -eq 0) {
                Write-Debug "Skipping empty file: $currentFilePath"
                continue # Go to the next file in $filesToProcess
            }

            $commandDataRaw = $null # Reset for each file
            try {
                # Read the CSV content
                # Use -ErrorAction Stop to catch parsing errors in the Catch block
                $commandDataRaw = Import-Csv -Path $currentFilePath -ErrorAction Stop

                # Check if import resulted in null/empty (e.g., only headers)
                if ($null -eq $commandDataRaw) {
                    Write-Debug "Skipping file with no data rows: $currentFilePath"
                    continue # Go to the next file
                }

                # If we successfully imported data, add this file's path to our list of processed files
                $processedFilePaths.Add($currentFilePath)

            } catch {
                # Catch errors during Import-Csv (e.g., file not found, access denied, malformed CSV)
                Write-Warning "Failed to read or parse CSV file '$currentFilePath'. Error: $($_.Exception.Message)"
                continue # Skip this file and proceed to the next
            }

            # Ensure iteration works correctly even if CSV has only one data row
            foreach ($row in @($commandDataRaw)) {
                # Validate that required columns exist AND contain non-whitespace data
                $props = $row.PSObject.Properties.Name
                if (($props -contains 'CommandScript') -and ($props -contains 'CustomName') `
                    -and (-not [string]::IsNullOrWhiteSpace($row.CommandScript)) `
                    -and (-not [string]::IsNullOrWhiteSpace($row.CustomName))) {

                    # Create the command object, add the sequential index and the SourceFile
                    $objectProperties = @{
                        Index         = $currentIndex
                        CommandScript = $row.CommandScript.Trim()
                        CustomName    = $row.CustomName.Trim()
                        SourceFile    = $currentFilePath
                        # Condition will be added below if valid
                    }
                    # 2. Check for and validate the Condition column value
                    if ($props -contains 'Condition') {
                        $conditionValueFromCsv = $row.Condition
                        if (-not [string]::IsNullOrWhiteSpace($conditionValueFromCsv)) {
                            # Add the trimmed Condition value to the properties hashtable
                            $objectProperties['Condition'] = $conditionValueFromCsv.Trim()
                        }
                    }
                    # 3. Create the PSCustomObject from the properties hashtable ONCE
                    $commandObject = [PSCustomObject]$objectProperties

                    # 4. Add the fully formed object to the list ONCE
                    $processedCommandData.Add($commandObject)

                    # 5. Increment index ONLY after successfully adding an object
                    $currentIndex++
                } else {
                    # Report skipped rows due to missing/empty required data
                    $missing = @()
                    if (-not ($props -contains 'CommandScript') -or [string]::IsNullOrWhiteSpace($row.CommandScript)) { $missing += "'CommandScript'" }
                    if (-not ($props -contains 'CustomName') -or [string]::IsNullOrWhiteSpace($row.CustomName)) { $missing += "'CustomName'" }
                    Write-Warning "Skipping row in '$currentFilePath' due to missing or empty required column(s): $($missing -join ', ')."
                }
            }
        } # End foreach ($fileInfo in $filesToProcess)

        # --- Check if *any* valid commands were found across all processed files ---
        if ($processedCommandData.Count -eq 0) {
            # Construct a message indicating the scope (specific group or all files)
            $scopeMsg = if ($PSBoundParameters.ContainsKey('CommandGroupFilter')) { "group '$CommandGroupFilter'" } else { 'any *.csv command file' }
            Write-Host "No valid commands found in $scopeMsg within '$Global:PowerPath_CommandDataDir'." -ForegroundColor Yellow
            # Clear globals since nothing was listed
            $global:LastListedPaths = $null
            $global:PowerPathLastListedSourceFile = $null
            $global:LastListSource = $null
            break # Exit list command
        }

        # --- Update Global Variables ---
        # Store the accumulated, indexed list (now including SourceFile)
        $global:LastListedPaths = $processedCommandData
        $global:LastListSource = 'powerpath_commands' # Source name indicates command listing
        # Store all *successfully* processed file paths, joined by a semicolon
        $global:PowerPathLastListedSourceFile = $processedFilePaths -join ';'
        Write-Debug "Stored $($processedCommandData.Count) commands from $($processedFilePaths.Count) file(s) in global:LastListedPaths"
        Write-Debug "Processed source file(s): $($global:PowerPathLastListedSourceFile)"

        # 4. Format and Display Commands
            # --- Command Listing Logic ---
            Write-Host ""

        $i = 1 # Initialize row counter for odd/even coloring

        foreach ($commandRow in $processedCommandData) {
            # Prepare parameters for the new function
            $funcParams = @{
                Index         = $commandRow.Index
                Name          = $commandRow.CustomName
                CommandScript = $commandRow.CommandScript
                RowNumber     = $i
                # ColorMode     = $effectiveColorMode
                # ColorConfig   = $powerpathConfi
            }
            # Conditionally add ConditionValue if the property exists on the object
            if ($commandRow.PSObject.Properties.Match('Condition').Count -gt 0) {
                 $funcParams.ConditionValue = $commandRow.Condition
            }
    
            # Call the new function and write its multi-line output
            $formattedOutput = Format-PowerPathCommandRow @funcParams
            Write-Host $formattedOutput
    
            $i++ # Increment row counter
        }

        # # --- end main command processing logic ---
        #endregion
    
        } else {
        #region Path Listing Logic    
        # --- Determine Effective Color Mode ---
        # Priority: Command-line parameter -> Config file -> Default (1)
        $effectiveColorMode = 1
        $updateConfig = $false
        
        if ($PSBoundParameters.ContainsKey('ColorMode')) {
            # Parameter was explicitly used
            $effectiveColorMode = $ColorMode
            Write-Debug "Using ColorMode from parameter: $effectiveColorMode"
    
            # Check if config exists and if the value needs updating
            if ($powerpathConfig -and $powerpathConfig.PSObject.Properties.Match('ColorMode').Count -gt 0) {
                if ($powerpathConfig.ColorMode -ne $ColorMode) {
                     Write-Verbose "Updating ColorMode configuration setting from $($powerpathConfig.ColorMode) to $ColorMode."
                     $powerpathConfig.ColorMode = $ColorMode
                     $updateConfig = $true
                } else {
                     Write-Debug "Parameter ColorMode ($ColorMode) matches config file. No update needed."
                }
            } else {
                Write-Warning "Cannot update configuration: \$powerpathConfig object not loaded or missing ColorMode property."
            }
    
        } elseif ($powerpathConfig -and $powerpathConfig.PSObject.Properties.Match('ColorMode').Count -gt 0) {
            # Parameter not used, use config file value (if valid)
            if ($powerpathConfig.ColorMode -in 1, 2, 3) {
                $effectiveColorMode = $powerpathConfig.ColorMode
                Write-Debug "Using ColorMode from config: $effectiveColorMode"
            } else {
                Write-Warning "Invalid ColorMode '$($powerpathConfig.ColorMode)' in config file. Using default mode 1 for this run."
                $effectiveColorMode = 1

            }
        } else {
            # Parameter not used and config value unavailable/invalid, use default
            Write-Debug "Using default ColorMode: $effectiveColorMode"
        }
    
        # --- Save Config if it was Updated ---
        if ($updateConfig -and $configFilePath) {
            try {
                # Use a sufficient depth to ensure nested objects like AdvancedColors are saved correctly
                $powerpathConfig | ConvertTo-Json -Depth 5 | Set-Content -Path $configFilePath -Encoding UTF8 -Force -ErrorAction Stop
                Write-Verbose "Configuration saved successfully to '$configFilePath'."
            } catch {
                Write-Warning "Failed to save updated configuration to '$configFilePath': $_"
            }
        }
        
        if ($All) {
            Update-MasterList -StorageDirectory $Global:PowerPath_StorageDir
            break
        }

        $targetDataFile = if ($Group) {
            Join-Path $Global:PowerPath_StorageDir "pp_list_$($Group.ToLower()).csv"
        } else {
            $Global:PowerPath_DataFile
        }
        $mappings = Get-PowerPathMappings -FilePath $targetDataFile
        $global:LastListedPaths = $mappings
        $global:LastListSource = 'powerpath' 
        $global:PowerPathLastListedSourceFile = $targetDataFile
        if ($mappings.Count -eq 0) {
            Write-Host "No paths saved in $(if ($Group) { "group '$Group'" } else { 'default storage' })"
            $global:LastListedPaths = $null
            break
        }
        # --- Cache Handling ---
        if ($ShowSize) {
            if (-not (Test-Path variable:global:PowerPathSizeCache)) {
                Write-Verbose "Initializing GLOBAL PowerPathSizeCache for the first time in this session."
                $global:PowerPathSizeCache = @{}
            }
            $groupKey = if ($Group) { $Group.ToLower() } else { 'default' }
            if (-not $global:PowerPathSizeCache.ContainsKey($groupKey)) {
                Write-Debug "Initializing size cache for group '$groupKey'"
                $global:PowerPathSizeCache[$groupKey] = @{}
            }
            $currentGroupCache = $global:PowerPathSizeCache[$groupKey]
            $currentListingPaths = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
        }
        # --- End Cache Handling ---

        $i = 1 # Initialize row counter

        Write-Host "" # Header Space
        # --- Main Listing Loop ---
        $mappings | ForEach-Object {
            $varNameDisplay = $_.VariableInfo.Name
            # --- Size Calculation/Caching ---
            $sizeStr = "N/A"
            if ($ShowSize) {
                $filePath = $_.Path
                [void]$currentListingPaths.Add($filePath)
                $item = Get-Item -LiteralPath $filePath -ErrorAction SilentlyContinue
                $cachedSizeUsed = $false # Keep this specific to the calc block
    
                if ($item) {
                    $currentLastWriteTimeUtc = $item.LastWriteTimeUtc
    
                    # Check if the path exists in the cache for this group
                    if ($currentGroupCache.ContainsKey($filePath)) {
                        $cachedInfo = $currentGroupCache[$filePath]
                        # Check if the LastWriteTime matches the cached one
                        if ($cachedInfo.LastWriteTimeUtc -eq $currentLastWriteTimeUtc) {
                            $sizeStr = $cachedInfo.Size # Use cached size
                            $cachedSizeUsed = $true
                            Write-Debug "Cache hit for '$filePath'"
                        } else {
                            Write-Debug "Cache stale for '$filePath' (Time mismatch)"
                            # Time mismatch, needs recalculation (handled below)
                        }
                    } else {
                        Write-Debug "Cache miss for '$filePath'"
                        # Not in cache, needs calculation (handled below)
                    }
    
                    # If size wasn't retrieved from cache, calculate and update cache
                    if (-not $cachedSizeUsed) {
                        Write-Debug "Calculating size for '$filePath'"
                        if ($item.PSIsContainer) {
                            # Folder: Use COM-based folder size calculation
                            $folderSize = Get-FolderSize -Path $filePath
                            $sizeStr = if ($folderSize) { $folderSize } else { "N/A" }
                        } else {
                            # File: Use .Length property and format
                            $sizeStr = Format-FileSize -Size $item.Length
                        }
                        # Update the cache with the new size and current timestamp
                        $currentGroupCache[$filePath] = @{
                            Size = $sizeStr
                            LastWriteTimeUtc = $currentLastWriteTimeUtc
                        }
                    }
                } else { # $item is null (path doesn't exist)
                    if ($currentGroupCache.ContainsKey($filePath)) {
                        Write-Debug "Removing non-existent path '$filePath' from cache"
                        $currentGroupCache.Remove($filePath)
                    }
                    # $sizeStr remains "N/A" from initialization above
                }
            }
            # --- End Size Calculation/Caching ---
            
            # --- Format and Output ---
            $rowString = Format-PowerPathListRow -Index $_.Index `
                                          -Name $varNameDisplay `
                                          -Size $sizeStr `
                                          -Path $_.Path `
                                          -RowNumber $i `
                                          -ColorMode $effectiveColorMode `
                                          -ColorConfig $powerpathConfig `
                                          -ShowSize $ShowSize.IsPresent

            Write-Host $rowString
            # --- End Format and Output ---
            $i++ # Increment row counter
        }# --- End ForEach-Object Process ---

        # --- Cache Cleanup ---
        # Remove entries from the cache that are no longer in the current listing for this group
        if ($ShowSize) {
            $cachedPathsToRemove = $currentGroupCache.Keys | Where-Object { -not $currentListingPaths.Contains($_) }
            if ($cachedPathsToRemove) {
                Write-Debug "Cleaning up stale cache entries for group '$groupKey': $($cachedPathsToRemove -join ', ')"
                foreach ($stalePath in $cachedPathsToRemove) {
                    $currentGroupCache.Remove($stalePath)
                }
            }
        }
        # --- End of Cache Cleanup ---
         Write-Host "" # Footer Space
         #endregion LIST COMMAND
    }
    }
    'remove' {
        #region REMOVE COMMAND
        Write-Debug "DEBUG: Remove command detected. Set: $($PSCmdlet.ParameterSetName)"

        if ($Index -le 0) { Write-Error "Invalid index"; break }

        # ---=== PRE-CHECKS ===---
        # 1. Check if the last list operation was actually 'powerpath list' or 'powerpath list -lc'
        $validSources = @('powerpath', 'powerpath_commands') # Define valid sources
        if ($null -eq $global:LastListSource -or $global:LastListSource -notin $validSources) { # Added $null check
            Write-Error "Cannot remove item. Last list source was '$($global:LastListSource)' (expected 'powerpath' or 'powerpath_commands'). Run 'pp list' or 'pp list -lc' first."
            break
        }
        # Store whether we're removing a path or command
        $removalType = $global:LastListSource
        Write-Debug "Removal type: $removalType"

        # 2. Check if the list and source file info exist
        if ($null -eq $global:LastListedPaths -or $global:LastListedPaths.Count -eq 0 -or ($removalType -eq 'powerpath' -and (-not $global:PowerPathLastListedSourceFile))) {
            Write-Error "No valid list data found from the previous 'pp list' command. Run 'pp list' or 'pp list -lc' again."
            break # Changed from return to break for consistency
        }
        # Get the list content from globals
        $mappings = [System.Collections.Generic.List[object]]@($global:LastListedPaths)

        # Check Index validity against the retrieved list
        if ($Index -gt $mappings.Count) { Write-Error "Index $Index out of range. List contains $($mappings.Count) items."; break }

        # Find the specific item to remove from the list based on Index
        $mappingToRemove = $mappings | Where-Object { $_.Index -eq $Index } | Select-Object -First 1
        if ($null -eq $mappingToRemove) { Write-Error "Could not find item for index $Index in the last listed results."; break }

        # --- Get key details from the mapping to remove ---
        $nameToRemove = $null # Initialize
        if ($mappingToRemove.PSObject.Properties.Name -contains 'CustomName') {
            $nameToRemove = $mappingToRemove.CustomName
        } else {
            # This is unlikely if List commands populate CustomName, but good safeguard
            Write-Error "Remove Error: Mapping object for Index $Index is missing 'CustomName' property."
            break
        }

        $contentToRemove = $null # Will hold path string or scriptblock string
        if ($removalType -eq 'powerpath_commands') {
            # For commands, the 'content' to match is the script block string
            if ($mappingToRemove.PSObject.Properties.Name -contains 'CommandScript') {
                $contentToRemove = $mappingToRemove.CommandScript
            } else {
                Write-Error "Remove Error: Command mapping object for '$nameToRemove' (Index $Index) is missing 'CommandScript' property."
                break
            }
        } else { # Assumes 'powerpath'
            # For paths, the 'content' to match is the file system path string
            if ($mappingToRemove.PSObject.Properties.Name -contains 'Path') {
                $contentToRemove = $mappingToRemove.Path
            } else {
                Write-Error "Remove Error: Path mapping object for '$nameToRemove' (Index $Index) is missing 'Path' property."
                break
            }
        }
        # Initial Debug Log - uses correctly derived values
        Write-Debug "Details identified for removal: Content='$contentToRemove', CustomName='$nameToRemove'"
        # --- End Get key details ---

        # ---=== Determine the Correct Target Data File ===---
        # Initialize variable to hold the single target file path
        $targetDataFile = $null

        if ($removalType -eq 'powerpath_commands') {
            # --- Handling Command Removal ---
            # Check if the mapping object has the SourceFile property we added earlier
            if ($mappingToRemove.PSObject.Properties.Name -contains 'SourceFile' -and (-not [string]::IsNullOrWhiteSpace($mappingToRemove.SourceFile))) {
                # Get the specific file path from the mapping object
                $targetDataFile = $mappingToRemove.SourceFile
                Write-Debug "Targeting specific command file based on SourceFile property: $targetDataFile"

                # Extra Check: Ensure the determined file actually exists before proceeding
                if (-not (Test-Path $targetDataFile -PathType Leaf)) {
                    Write-Error "The source file '$targetDataFile' for index $Index no longer exists or is not a file. Cannot remove command."
                    break
                }
            } else {
                # This should not happen if 'pp ls -lc' ran correctly, but added as a safeguard
                Write-Error "Could not determine the source file for command index $Index. The 'SourceFile' property is missing or empty in the last list results. Please run 'pp ls -lc' again."
                break
            }
        } elseif ($removalType -eq 'powerpath') {
            # --- Handling Path Removal (Original Logic) ---
            # Use the single path list file stored in the global (as set by 'pp ls')
            $targetDataFile = $global:PowerPathLastListedSourceFile
            Write-Debug "Targeting path list file: $targetDataFile"

            # Extra Check: Ensure the path list file exists
            if (-not (Test-Path $targetDataFile -PathType Leaf)) {
                Write-Error "The source path list file '$targetDataFile' could not be found or is not a file. Cannot remove path."
                break
            }
        } else {
            # This case should be caught by the initial $validSources check, but included for robustness
            Write-Error "Internal error: Unknown removal type '$removalType'."
            break
        }
        # ---=== End Target Data File Determination ===---

        # Phase 5 (E4-04): refuse to modify a damaged path data file (it may
        # have been damaged after the listing was taken). Command WS3 guard
        # parity: command removals are gated the same way, with -Kind
        # 'Commands'; the path call above is unchanged.
        if ($removalType -eq 'powerpath' -and -not (Assert-PowerPathFileWritable -FilePath $targetDataFile)) { break }
        if ($removalType -eq 'powerpath_commands' -and -not (Assert-PowerPathFileWritable -FilePath $targetDataFile -Kind 'Commands')) { break }

        # Wrap core logic in Try/Catch for better error handling
        try {
            # --- Verify Listing Snapshot Against File (Paths Only) ---
            # DP-2b/R14 + DP-2a/R6 gate: before ANY mutation (the variable removal
            # below included), confirm the file row at the target Index is still
            # the snapshot row (Index + Path). On any mismatch, refuse and change
            # nothing. Command removals do not take this path.
            if ($removalType -eq 'powerpath') {
                $verifyContent = @()
                try {
                    $verifyImported = Import-Csv -Path $targetDataFile -ErrorAction Stop
                    if ($null -ne $verifyImported) { $verifyContent = @($verifyImported) }
                } catch {
                    Write-Error "Remove: Failed to read or parse target file '$targetDataFile'. Error: $($_.Exception.Message)"
                    break
                }
                # Phase 5: a snapshot row whose index was healed at load has no
                # stored index in the file to compare against - verify it through
                # the same healing lens (effective index + Path). Stored-index
                # rows keep the original comparison. Either way the gate is the
                # same: the row in the file must be the row that was listed.
                $snapshotHealed = ($mappingToRemove.PSObject.Properties.Name -contains 'IndexHealed' -and $mappingToRemove.IndexHealed)
                if ($snapshotHealed) {
                    $null = Resolve-PowerPathRowIndices -Rows $verifyContent
                    $rowsAtIndex = @($verifyContent | Where-Object { $_.EffectiveIndex -eq $Index })
                } else {
                    $verifyIndexString = $Index.ToString()
                    $rowsAtIndex = @($verifyContent | Where-Object { $_.Index -eq $verifyIndexString })
                }
                $matchingRows = @($rowsAtIndex | Where-Object { $_.Path -eq $contentToRemove })
                if ($matchingRows.Count -eq 0) {
                    if ($rowsAtIndex.Count -eq 0) {
                        Write-Error "Cannot remove item. The listing is stale: index $Index no longer exists in the current file. Run 'pp list' again."
                    } else {
                        Write-Error "Cannot remove item. The listing is stale: index $Index was listed as path '$contentToRemove', but the file now has '$($rowsAtIndex[0].Path)' at that index. Run 'pp list' again."
                    }
                    break
                }
                if ($matchingRows.Count -gt 1) {
                    Write-Error "Cannot remove item. Index $Index with path '$contentToRemove' matches $($matchingRows.Count) rows in the current file, so the target is ambiguous. Nothing was deleted. Run 'pp list' again or fix the file."
                    break
                }
                Write-Debug "Remove: Snapshot verified against file (Index $Index, Path '$contentToRemove')."
            }
            # --- Verify Listing Snapshot Against File (Commands, C2 / S-C1) ---
            # Plan §6 option (a), mirroring the path gate above: the snapshot
            # rows belonging to the target SourceFile, in listing order,
            # correspond one-to-one to the file's valid rows in file order
            # (valid = the acceptance rule 'list -lc' itself uses: non-empty
            # CommandScript and CustomName). The target is the k-th valid row,
            # where k is the snapshot row's position among that file's snapshot
            # rows. Confirm its CustomName + CommandScript still match the
            # snapshot before ANY mutation (the variable removal below
            # included); on any mismatch, refuse and change nothing.
            $commandTargetPosition = -1 # k; set by this verify, used by the save filter below
            $commandValidRowFilter = {
                $rowProps = $_.PSObject.Properties.Name
                ($rowProps -contains 'CommandScript') -and ($rowProps -contains 'CustomName') -and
                (-not [string]::IsNullOrWhiteSpace($_.CommandScript)) -and (-not [string]::IsNullOrWhiteSpace($_.CustomName))
            }
            if ($removalType -eq 'powerpath_commands') {
                $verifyContent = @()
                try {
                    $verifyImported = Import-Csv -Path $targetDataFile -ErrorAction Stop
                    if ($null -ne $verifyImported) { $verifyContent = @($verifyImported) }
                } catch {
                    Write-Error "Remove: Failed to read or parse target file '$targetDataFile'. Error: $($_.Exception.Message)"
                    break
                }
                $snapshotRowsForFile = @($mappings | Where-Object { $_.SourceFile -eq $targetDataFile })
                for ($pos = 0; $pos -lt $snapshotRowsForFile.Count; $pos++) {
                    if ($snapshotRowsForFile[$pos].Index -eq $Index) { $commandTargetPosition = $pos; break }
                }
                $verifyValidRows = @($verifyContent | Where-Object $commandValidRowFilter)
                if ($commandTargetPosition -lt 0 -or $commandTargetPosition -ge $verifyValidRows.Count) {
                    Write-Error "Cannot remove item. The listing is stale: index $Index no longer exists in the current file. Run 'pp list -lc' again."
                    break
                }
                $verifiedRow = $verifyValidRows[$commandTargetPosition]
                if ($verifiedRow.CustomName.Trim() -ne $nameToRemove -or $verifiedRow.CommandScript.Trim() -ne $contentToRemove) {
                    Write-Error "Cannot remove item. The listing is stale: index $Index was listed as command '$nameToRemove', but the file now has '$($verifiedRow.CustomName.Trim())' at that position. Run 'pp list -lc' again."
                    break
                }
                Write-Debug "Remove: Snapshot verified against file (Index $Index, command '$nameToRemove' at valid-row position $($commandTargetPosition + 1) of '$targetDataFile')."
            }
            # --- End Verify Listing Snapshot ---

            # --- Determine Variable Name and Remove Associated Global Variable ---
            $varNameToRemove = $null # Initialize
            $removedItemDisplay = "[Name Error]" # Fallback for final message

            # Determine name based on removal type
            if ($removalType -eq 'powerpath_commands') {
                $varNameToRemove = $mappingToRemove.CustomName
                $removedItemDisplay = "'$($varNameToRemove)'" # Use CustomName for display
                Write-Debug "Identified command variable name from CustomName: '$varNameToRemove'"
            } elseif ($removalType -eq 'powerpath') {
                # For paths, first try VariableInfo.Name
                if ($mappingToRemove.PSObject.Properties.Name -contains 'VariableInfo' -and $null -ne $mappingToRemove.VariableInfo -and $mappingToRemove.VariableInfo.PSObject.Properties.Name -contains 'Name' -and -not [string]::IsNullOrWhiteSpace($mappingToRemove.VariableInfo.Name)) {
                    $varNameToRemove = $mappingToRemove.VariableInfo.Name
                    $removedItemDisplay = "'$($varNameToRemove)'" # Use Variable Name for display
                    Write-Debug "Identified path variable name from VariableInfo.Name: '$varNameToRemove'"
                }
                # If VariableInfo didn't work, try CustomName as fallback for paths
                elseif (-not [string]::IsNullOrWhiteSpace($mappingToRemove.CustomName)) {
                    $varNameToRemove = $mappingToRemove.CustomName
                    $removedItemDisplay = "'$($varNameToRemove)' (CustomName)" # Indicate it was custom name
                    Write-Warning "Using CustomName as fallback variable name for path Index $Index."
                }
                # If still no name, try deriving from path (last resort)
                elseif (-not [string]::IsNullOrWhiteSpace($mappingToRemove.Path)) { # CORRECT: Use .Path for paths
                    $derivedVarInfo = Get-PowerPathVariableInfo -Path $mappingToRemove.Path -PathIndex $mappingToRemove.Index -CustomName $null # CORRECT: Use .Path
                    if ($derivedVarInfo -and -not [string]::IsNullOrWhiteSpace($derivedVarInfo.Name)) {
                        $varNameToRemove = $derivedVarInfo.Name
                        $removedItemDisplay = "'$($mappingToRemove.Path)' (Derived Name: $varNameToRemove)" # CORRECT: Use .Path
                        Write-Warning "Could not find VariableInfo.Name or CustomName for path Index $Index. Using derived name '$varNameToRemove'."
                    }
                }
            }

            # Now, only if we successfully determined a name, try to remove the variable
            if (-not [string]::IsNullOrWhiteSpace($varNameToRemove)) {
                $existingVar = Get-Variable -Scope Global -Name $varNameToRemove -ErrorAction SilentlyContinue
                    if ($null -ne $existingVar) {
                        Write-Debug "Removing global variable '$varNameToRemove'."
                        Remove-Variable -Scope Global -Name $varNameToRemove -Force -ErrorAction SilentlyContinue
                    } else {
                        Write-Debug "Global variable '$varNameToRemove' not found, no need to remove."
                    }
            } else {
                Write-Warning "Could not determine a variable name for index $Index to remove."
            }
            # --- End Variable Removal ---

            # --- Read, Filter, Re-index (if needed), and Save the specific Target File Conditionally ---
            try {
                # Read the current content ONLY from the specific target file
                $targetFileContent = @() # Default to empty array
                if (Test-Path $targetDataFile -PathType Leaf) {
                    try {
                        # Use -Delimiter ',' explicitly if needed, though usually auto-detected
                        $importedData = Import-Csv -Path $targetDataFile -ErrorAction Stop
                        if ($null -ne $importedData) { $targetFileContent = @($importedData) }
                    } catch {
                        Write-Error "Remove: Failed to read or parse target file '$targetDataFile'. Error: $($_.Exception.Message)"
                        # Use 'continue' to skip to the next top-level command in the switch, or 'return'/'exit' if fatal
                        break
                    }
                } else {
                    # If file doesn't exist, there's nothing to remove from it. Content remains empty.
                    Write-Warning "Remove: Target file '$targetDataFile' not found or is not a file. Assuming empty."
                }

                # Filter the content read *FROM THE FILE*, excluding the target row.
                # Paths (DP-2a/R6): exclude exactly the verified snapshot row, matched
                # on Index + Path ($contentToRemove), so duplicate-Index rows survive.
                # Commands (C2): exclude exactly the verified row - the
                # $commandTargetPosition-th valid row of this read, matched by
                # object identity - never every stored-Index match.
                $indexAsString = $Index.ToString()
                if ($removalType -eq 'powerpath') {
                    if ($snapshotHealed) {
                        # Healed target: drop exactly the verified row, matched by
                        # effective index + Path through the healing lens.
                        $null = Resolve-PowerPathRowIndices -Rows $targetFileContent
                        $contentToSave = $targetFileContent | Where-Object { -not ($_.EffectiveIndex -eq $Index -and $_.Path -eq $contentToRemove) }
                    } else {
                        $contentToSave = $targetFileContent | Where-Object { -not ($_.Index -eq $indexAsString -and $_.Path -eq $contentToRemove) }
                    }
                } else {
                    $validRowsNow = @($targetFileContent | Where-Object $commandValidRowFilter)
                    if ($commandTargetPosition -lt 0 -or $commandTargetPosition -ge $validRowsNow.Count) {
                        Write-Error "Remove: The verified command row at valid-row position $($commandTargetPosition + 1) could not be re-located in '$targetDataFile'. File not modified."
                        break
                    }
                    $verifiedRowNow = $validRowsNow[$commandTargetPosition]
                    $contentToSave = $targetFileContent | Where-Object { -not [object]::ReferenceEquals($_, $verifiedRowNow) }
                }

                # Local variable for re-indexed data, needed ONLY if saving paths AND updating path vars/map later
                $reindexedContentToSave = $null # Reset before conditional population

                # Prepare content for Set-Content based on type
                $csvContent = [System.Collections.Generic.List[string]]::new()

                if ($removalType -eq 'powerpath') {
                    # --- Re-index and Format for PATH file (Index, Path, CustomName) ---
                    $reindexedContentToSave = [System.Collections.Generic.List[object]]::new()
                    $currentIndex = 1
                    # CORRECT: Sort the filtered content ($contentToSave) before re-indexing
                    foreach ($item in ($contentToSave | Sort-Object Path)) {
                        $props = @{ Index = $currentIndex; Path = $item.Path; CustomName = $item.CustomName }
                        $reindexedContentToSave.Add([PSCustomObject]$props)
                        $currentIndex++
                    }
                    Write-Debug "Remove: Saving $($reindexedContentToSave.Count) re-indexed path items back to $targetDataFile."

                    $csvContent.Add('"Index","Path","CustomName"') # Header includes Index
                    $reindexedContentToSave | ForEach-Object {
                        # Handle potential $null values during replacement
                        $escapedPath = if ($null -ne $_.Path) { $_.Path -replace '"','""' } else { '' }
                        $escapedName = if ($null -ne $_.CustomName) { $_.CustomName -replace '"','""' } else { '' }
                        $csvContent.Add(('"{0}","{1}","{2}"' -f $_.Index, $escapedPath, $escapedName)) # Format includes Index
                    }

                } elseif ($removalType -eq 'powerpath_commands') {
                    # --- MODIFIED: Re-index Commands Logic ---
                    # Preserve the Condition column when the source file has one (R8),
                    # mirroring the column decision in 'pp set'. Files without the
                    # column keep the exact three-column output.
                    $hasConditionColumn = ($targetFileContent.Count -gt 0 -and $targetFileContent[0].PSObject.Properties.Name -contains 'Condition')
                    $reindexedCommands = [System.Collections.Generic.List[object]]::new()
                    $currentIndex = 1
                    # Preserve the file's existing row order AND each surviving
                    # row's stored Index: row order is a plan's only ordering, so
                    # remove must not sort or renumber the survivors (unlike the
                    # path branch above, whose file is Path-sorted by design).
                    # $currentIndex remains only as a fallback for a row that
                    # carries no Index value at all.
                    Write-Debug "Remove: Saving commands in existing file order (no sort, no renumber)."
                    foreach ($item in $contentToSave) {
                        # Ensure properties exist before accessing
                        $script = if ($item.PSObject.Properties.Name -contains 'CommandScript') { $item.CommandScript } else { '' }
                        $name = if ($item.PSObject.Properties.Name -contains 'CustomName') { $item.CustomName } else { '' }
                        $condition = if ($item.PSObject.Properties.Name -contains 'Condition') { $item.Condition } else { '' }
                        $indexValue = if ($item.PSObject.Properties.Name -contains 'Index' -and -not [string]::IsNullOrWhiteSpace([string]$item.Index)) { $item.Index } else { $currentIndex }

                        $props = @{ Index = $indexValue; CommandScript = $script; CustomName = $name; Condition = $condition }
                        $reindexedCommands.Add([PSCustomObject]$props)
                        $currentIndex++
                    }
                    Write-Debug "Remove: Saving $($reindexedCommands.Count) re-indexed command items back to $targetDataFile."
                    if ($hasConditionColumn) { $csvContent.Add('"Index","CommandScript","CustomName","Condition"') } else { $csvContent.Add('"Index","CommandScript","CustomName"') }
                    $reindexedCommands | ForEach-Object {
                        $escapedContent = if ($null -ne $_.CommandScript) { $_.CommandScript -replace '"','""' } else { '' }
                        $escapedName = if ($null -ne $_.CustomName) { $_.CustomName -replace '"','""' } else { '' }
                        if ($hasConditionColumn) {
                            $escapedCondition = if ($null -ne $_.Condition) { $_.Condition -replace '"','""' } else { '' }
                            $csvContent.Add(('"{0}","{1}","{2}","{3}"' -f $_.Index, $escapedContent, $escapedName, $escapedCondition))
                        } else {
                            $csvContent.Add(('"{0}","{1}","{2}"' -f $_.Index, $escapedContent, $escapedName))
                        }
                    }
                    # No need to assign to $reindexedContentToSave as commands don't use it post-save in your original code

                } else {
                    Write-Error "Remove: Cannot determine save format for unknown type '$removalType'."
                    # break (or handle error)
                }

                # Write the content array to the file, overwriting completely
                # Use try/catch for the critical file write operation
                try {
                    # Ensure directory exists before writing (important if file didn't exist)
                    $targetDir = Split-Path -Path $targetDataFile -Parent
                    if (-not (Test-Path -Path $targetDir -PathType Container)) {
                        Write-Debug "Creating directory: $targetDir"
                        New-Item -Path $targetDir -ItemType Directory -Force -ErrorAction Stop | Out-Null
                    }

                    if ($csvContent.Count -gt 0) { # Check if there's anything to write (at least a header)
                        Write-Debug "Writing $($csvContent.Count) lines to $targetDataFile"
                        # Atomic save (Phase 5): temp file in the same directory, then swap into place
                        Write-PowerPathLinesAtomic -Path $targetDataFile -Lines @($csvContent)
                    } else {
                        # This case means the file was empty or only contained the item we removed
                        Write-Warning "Resulting content for $targetDataFile is empty. Ensuring file is empty or has only header."
                        # Write just the header back if it was a known type, otherwise clear
                        if($removalType -eq 'powerpath') {
                            Write-PowerPathLinesAtomic -Path $targetDataFile -Lines @('"Index","Path","CustomName"')
                        } elseif ($removalType -eq 'powerpath_commands') {
                            Write-PowerPathLinesAtomic -Path $targetDataFile -Lines @('"Index","CommandScript","CustomName"')
                        } else {
                            Write-PowerPathLinesAtomic -Path $targetDataFile -Lines @() # Fallback, clear unknown (empty file via swap)
                        }
                    }
                } catch {
                    Write-Error "Remove: Failed to write content to '$targetDataFile'. Error: $($_.Exception.Message)"
                    break # Exit if file cannot be written
                }
                # --- End Re-index and Conditional Save ---

            # This catch handles errors from the file read/filter/reindex/save process
            } catch {
                Write-Error "Remove: Failed during file processing or saving for '$targetDataFile'. Error: $($_.Exception.Message)"
                break # Exit switch case on critical file processing error
            }
            # --- END OF FILE PROCESSING BLOCK ---

            # --- Post-Save Actions (Cache Invalidation, Variable Updates) ---
            if ($removalType -eq 'powerpath') {
                # --- Cache Invalidation --- 
                if ($PSBoundParameters.ContainsKey('Debug') -and (-not (Test-Path variable:Global:PowerPath_DataFile))) { Write-Warning "Variable 'Global:PowerPath_DataFile' needed for cache invalidation not found." }
                if ($null -ne $Global:PowerPath_DataFile) { # Example using script scope
                    $groupNameForInvalidation = if ($targetDataFile -ne $Global:PowerPath_DataFile) { [System.IO.Path]::GetFileNameWithoutExtension($targetDataFile) -replace 'pp_list_' } else { 'default' }
                    if ((Test-Path variable:global:PowerPathSizeCache) -and
                        $global:PowerPathSizeCache -is [System.Collections.IDictionary] -and
                        $global:PowerPathSizeCache.ContainsKey($groupNameForInvalidation)) {
                        Write-Debug "Invalidating size cache for group '$groupNameForInvalidation' due to remove operation."
                        $global:PowerPathSizeCache.Remove($groupNameForInvalidation)
                    }
                } 

                # --- Update Path Variables ---
                # This ensures remaining variables reflect correct indices after removal
                Write-Debug "Updating path variables after remove using re-indexed data..."
                if ($null -ne $reindexedContentToSave) { # Use the list re-indexed during the save step
                    foreach ($mapping in $reindexedContentToSave) {
                        try { # Add inner try/catch for robustness
                            $varInfo = Get-PowerPathVariableInfo -Path $mapping.Path -PathIndex $mapping.Index -CustomName $mapping.CustomName
                            $mappingObj = [PSCustomObject]@{ Path = $mapping.Path; VariableInfo = $varInfo }
                            Set-PowerPathGlobalVariable -Mapping $mappingObj # Update/Create variables
                        } catch {
                            Write-Warning "Remove: Failed to update global variable for Index $($mapping.Index) ('$($mapping.CustomName)' / '$($mapping.Path)'). Error: $($_.Exception.Message)"
                        }
                    }
                } else { Write-Warning "Remove: Re-indexed content for variable update was null (This shouldn't happen for paths if items remained)." }

                # --- Remove Orphaned Variables of Renumbered Survivors ---
                # The loop above only creates/updates variables under their NEW names.
                # A survivor whose variable name changed because its index changed
                # (numeric or leaf-derived names) would otherwise keep its OLD variable
                # as well, still pointing at the surviving path. Remove those orphans:
                # pre-remove snapshot names that are not among the new names and whose
                # variable still points at that survivor's path.
                if ($null -ne $reindexedContentToSave) {
                    $newVarNames = @($reindexedContentToSave | ForEach-Object {
                        (Get-PowerPathVariableInfo -Path $_.Path -PathIndex $_.Index -CustomName $_.CustomName).Name
                    })
                    foreach ($oldMapping in $mappings) {
                        # Skip the removed item itself (its variable was already removed pre-save)
                        if ($oldMapping.Index -eq $mappingToRemove.Index -and $oldMapping.Path -eq $mappingToRemove.Path) { continue }
                        $oldVarName = $null
                        if ($oldMapping.PSObject.Properties.Name -contains 'VariableInfo' -and $null -ne $oldMapping.VariableInfo -and -not [string]::IsNullOrWhiteSpace($oldMapping.VariableInfo.Name)) {
                            $oldVarName = $oldMapping.VariableInfo.Name
                        } elseif (-not [string]::IsNullOrWhiteSpace($oldMapping.CustomName)) {
                            $oldVarName = $oldMapping.CustomName
                        } else {
                            $oldVarName = (Get-PowerPathVariableInfo -Path $oldMapping.Path -PathIndex $oldMapping.Index -CustomName $oldMapping.CustomName).Name
                        }
                        if (-not [string]::IsNullOrWhiteSpace($oldVarName) -and $newVarNames -notcontains $oldVarName) {
                            $orphanVar = Get-Variable -Scope Global -Name $oldVarName -ErrorAction SilentlyContinue
                            if ($null -ne $orphanVar -and $orphanVar.Value -eq $oldMapping.Path) {
                                Write-Debug "Removing orphaned global variable '$oldVarName' (old name for surviving path '$($oldMapping.Path)')."
                                Remove-Variable -Scope Global -Name $oldVarName -Force -ErrorAction SilentlyContinue
                            }
                        }
                    }
                }
                # --- End Remove Orphaned Variables ---

                # --- Update Global Map Cache ---
                # Update $global:powerpathMappings only if it was the default list being modified
                if ($null -ne $Global:PowerPath_DataFile -and ($targetDataFile -eq $Global:PowerPath_DataFile)) { 
                    if ($null -ne $reindexedContentToSave){
                        # Create a new list from the reindexed objects, ensuring VariableInfo is populated
                        $updatedGlobalMappings = [System.Collections.Generic.List[object]]::new()
                        $reindexedContentToSave | ForEach-Object {
                            $varInfo = Get-PowerPathVariableInfo -Path $_.Path -PathIndex $_.Index -CustomName $_.CustomName
                            $updatedGlobalMappings.Add([PSCustomObject]@{ Index=$_.Index; Path=$_.Path; CustomName=$_.CustomName; VariableInfo=$varInfo })
                        }
                        $global:powerpathMappings = $updatedGlobalMappings
                        Write-Debug "Updated global:powerpathMappings for default list."
                    } else { Write-Warning "Remove: Re-indexed content for global map update was null."}
                }
                # --- End Update Global Map Cache ---

            } elseif ($removalType -eq 'powerpath_commands') {
                # No specific post-save actions needed for command removal besides removing the old variable (done earlier)
                Write-Debug "No post-save variable actions required for command removal."
            }
            # --- End Post-Save Actions ---

            # --- Final Success Message ---
            # Determine group name from file path for message
            $groupName = $null
            $fileNameNoExt = [System.IO.Path]::GetFileNameWithoutExtension($targetDataFile)
            if ($fileNameNoExt -eq 'pp_commands' -or $fileNameNoExt -eq 'pp_list') {
                # Default file, no group name needed in message context
                $groupName = $null
            } elseif ($fileNameNoExt -match '^pp_(?:list|commands)_(.+)$') {
                # File has a group suffix
                $groupName = $Matches[1]
            } # Else: Could be an unexpected filename, groupName remains null

            # Construct the group part of the message
            $groupMsg = if ($null -ne $groupName) { "from group '$groupName'" } else { 'from default list' }
            # Determine item type for message (already determined earlier)
            $itemType = if ($removalType -eq 'powerpath_commands') { 'command' } else { 'path' }

            # Phase 5 (E4-16 cosmetic): for paths, the slot after 'path' must show
            # the removed row's Path - $removedItemDisplay holds the variable NAME
            # (e.g. "Removed index 1 (path 'alpha')" for a bookmark whose path is
            # '/.../alpha'), which reads as if the name were the path. The command
            # branch keeps its name display, unchanged.
            if ($removalType -eq 'powerpath') {
                $removedItemDisplay = "'$contentToRemove'"
            }

            # Construct and write message (using $groupMsg)
            Write-Host "Removed index $Index ($itemType $removedItemDisplay) $groupMsg"
            # --- End Final Success Message ---

        # This is the main Try block's catch
        } catch {
            # General catch for errors during the main removal process (after pre-checks)
            # Specific errors should ideally be caught and handled within sub-blocks
            Write-Error "Failed to remove item at index $Index. Error: $($_.Exception.Message)"
            # Consider logging $PSItem.ScriptStackTrace here if debugging complex issues
        }
        #endregion REMOVE COMMAND
    }
    'rename' {
        #region RENAME COMMAND
        Write-Debug "DEBUG: Rename command detected. Set: $($PSCmdlet.ParameterSetName)"

        # --- Initial Parameter Validation ---
        if ($Index -le 0) { Write-Error "Invalid index '$Index'. Must be positive."; break }
        if (-not (Test-IsValidVariableName -Name $NewName)) { Write-Error "Invalid new variable name '$NewName'. Check naming rules."; break } # Use break for consistency
        if ($NewName -match '^\d+$') { Write-Error "Invalid new name '$NewName'. Cannot be purely numeric."; break }

        # ---=== PRE-CHECKS ===---
        # 1. Check if the last list operation was valid
        $validSources = @('powerpath', 'powerpath_commands')
        if ($null -eq $global:LastListSource -or $global:LastListSource -notin $validSources) {
            Write-Error "Cannot rename item. Last list source was '$($global:LastListSource)' (expected 'powerpath' or 'powerpath_commands'). Run 'pp list' or 'pp list -lc' first."
            break
        }
        $renameType = $global:LastListSource
        Write-Debug "Rename type: $renameType"

        # 2. Check if the list data exists
        if ($null -eq $global:LastListedPaths -or $global:LastListedPaths.Count -eq 0) {
            Write-Error "No valid list data found from the previous 'pp list' command. Run 'pp list' or 'pp list -lc' again."
            break
        }
        # Check required file info exists for paths
        if ($renameType -eq 'powerpath' -and (-not $global:PowerPathLastListedSourceFile)) {
            Write-Error "No source file path found for the last 'pp list' command. Run 'pp list' again."
            break
        }

        # Get the list content from globals
        $mappings = [System.Collections.Generic.List[object]]@($global:LastListedPaths)

        # Check Index validity AFTER getting mappings
        if ($Index -gt $mappings.Count) { Write-Error "Index $Index out of range. List contains $($mappings.Count) items."; break }

        # Find the specific item to rename
        $oldMapping = $mappings | Where-Object { $_.Index -eq $Index } | Select-Object -First 1
        if ($null -eq $oldMapping) { Write-Error "Could not find item for index $Index in the last listed results."; break }

        # --- Name Conflict Validation ---
        Write-Debug "Validating new name '$NewName'..."
        $otherMappings = $mappings | Where-Object { $_.Index -ne $Index }
        $conflictingItem = $null

        if ($renameType -eq 'powerpath_commands') {
            # For commands, check against CustomName only
            $conflictingItem = $otherMappings | Where-Object { $_.PSObject.Properties.Name -contains 'CustomName' -and $_.CustomName -eq $NewName } -ErrorAction SilentlyContinue | Select-Object -First 1
            if ($conflictingItem) {
                Write-Error "New name '$NewName' conflicts with existing command CustomName at Index $($conflictingItem.Index)."
                break
            }
            Write-Debug "- Passed conflict check against other command CustomNames."
        } elseif ($renameType -eq 'powerpath') {
            # For paths, check against CustomName AND derived VariableInfo.Name
            $conflictingItem = $otherMappings | Where-Object { $_.PSObject.Properties.Name -contains 'CustomName' -and $_.CustomName -eq $NewName } -ErrorAction SilentlyContinue | Select-Object -First 1
            if ($conflictingItem) {
                Write-Error "New name '$NewName' conflicts with existing path CustomName at Index $($conflictingItem.Index)."
                break
            }
            $conflictingDerivedItem = $otherMappings | Where-Object {
                $_.PSObject.Properties.Name -contains 'VariableInfo' -and
                $null -ne $_.VariableInfo -and
                $_.VariableInfo.PSObject.Properties.Name -contains 'Name' -and
                $_.VariableInfo.Name -eq $NewName
            } -ErrorAction SilentlyContinue | Select-Object -First 1

            if ($conflictingDerivedItem) {
                $conflictingIndex = $conflictingDerivedItem.Index
                Write-Error "New name '$NewName' conflicts with variable name derived from path at Index $conflictingIndex."
                break
            }
            Write-Debug "- Passed conflict check against other path CustomNames and derived names."
        }

        # Check against Global/Env variables
        $globalVarExists = Get-Variable -Scope Global -Name $NewName -ErrorAction SilentlyContinue
        $envVarExists = $null -ne [Environment]::GetEnvironmentVariable($NewName)
        if ($globalVarExists) { Write-Warning "New name '$NewName' may conflict with an existing PowerShell Global variable." }
        if ($envVarExists) { Write-Warning "New name '$NewName' may conflict with an existing Environment variable." }
        Write-Debug "- Passed conflict check against global/environment variables."
        Write-Debug "- Index $Index is within range."
        # --- End Name Conflict Validation ---

        # Wrap core rename logic in Try/Catch
        try {
            # --- Get Key Details from Old Mapping (BEFORE Removing Variable) ---
            $customNameToMatch = $null
            if ($oldMapping.PSObject.Properties.Name -contains 'CustomName') {
                $customNameToMatch = $oldMapping.CustomName # Store original CustomName
            } else { Write-Error "Rename Error: Item at index $Index is missing 'CustomName' property."; break }

            $contentToMatch = $null # Will hold original path string or scriptblock string
            $oldValue = $null       # Will hold original content for setting new variable (commands) or comparison
            if ($renameType -eq 'powerpath_commands') {
                if ($oldMapping.PSObject.Properties.Name -contains 'CommandScript') {
                    $contentToMatch = $oldMapping.CommandScript
                    $oldValue = $contentToMatch # For commands, oldValue IS the content
                } else { Write-Error "Rename Error: Command object for '$customNameToMatch' (Index $Index) is missing 'CommandScript' property."; break }
            } else { # Assumes 'powerpath'
                if ($oldMapping.PSObject.Properties.Name -contains 'Path') {
                    $contentToMatch = $oldMapping.Path
                    $oldValue = $contentToMatch # For paths, oldValue IS the content (path string)
                } else { Write-Error "Rename Error: Path object for '$customNameToMatch' (Index $Index) is missing 'Path' property."; break }
            }
            Write-Debug "Rename: Original content to match: '$contentToMatch'"
            Write-Debug "Rename: Original CustomName to match: '$customNameToMatch'"
            # --- End Get Key Details ---

            # ---=== Determine the Correct Target Data File ===---
            $targetDataFile = $null
            if ($renameType -eq 'powerpath_commands') {
                if ($oldMapping.PSObject.Properties.Name -contains 'SourceFile' -and (-not [string]::IsNullOrWhiteSpace($oldMapping.SourceFile))) {
                    $targetDataFile = $oldMapping.SourceFile
                    Write-Debug "Rename: Targeting specific command file based on SourceFile property: $targetDataFile"
                    if (-not (Test-Path $targetDataFile -PathType Leaf)) {
                        Write-Error "Rename: The source command file '$targetDataFile' for index $Index no longer exists or is not a file. Cannot rename."
                        break
                    }
                } else {
                    Write-Error "Rename: Could not determine the source file for command index $Index. 'SourceFile' property missing/empty. Run 'pp ls -lc' again."
                    break
                }
            } elseif ($renameType -eq 'powerpath') {
                $targetDataFile = $global:PowerPathLastListedSourceFile
                Write-Debug "Rename: Targeting path list file: $targetDataFile"
                if (-not (Test-Path $targetDataFile -PathType Leaf)) {
                    Write-Error "Rename: The source path list file '$targetDataFile' could not be found or is not a file. Cannot rename."
                    break
                }
            } else {
                Write-Error "Rename: Internal error: Unknown rename type '$renameType'."
                break
            }
            # ---=== End Target Data File Determination ===---

            # Phase 5 (E4-04): refuse to modify a damaged path data file.
            # Command WS3 guard parity: command renames are gated the same
            # way, with -Kind 'Commands'; the path call above is unchanged.
            if ($renameType -eq 'powerpath' -and -not (Assert-PowerPathFileWritable -FilePath $targetDataFile)) { break }
            if ($renameType -eq 'powerpath_commands' -and -not (Assert-PowerPathFileWritable -FilePath $targetDataFile -Kind 'Commands')) { break }

            # --- Verify Listing Snapshot Against File (Paths Only) ---
            # DP-2b/R14 gate, same seam as remove: before ANY mutation (the old
            # variable removal below included), confirm the file row at the target
            # Index is still the snapshot row (Index + Path). On any mismatch,
            # refuse and change nothing. Command renames do not take this path.
            if ($renameType -eq 'powerpath') {
                $verifyContent = @()
                try {
                    $verifyImported = Import-Csv -Path $targetDataFile -ErrorAction Stop
                    if ($null -ne $verifyImported) { $verifyContent = @($verifyImported) }
                } catch {
                    Write-Error "Rename: Failed to read/parse target file '$targetDataFile'. Error: $($_.Exception.Message)"
                    break
                }
                # Phase 5: healed snapshot rows verify through the healing lens
                # (effective index + Path), exactly as in remove. Stored-index
                # rows keep the original comparison.
                $snapshotHealed = ($oldMapping.PSObject.Properties.Name -contains 'IndexHealed' -and $oldMapping.IndexHealed)
                if ($snapshotHealed) {
                    $null = Resolve-PowerPathRowIndices -Rows $verifyContent
                    $rowsAtIndex = @($verifyContent | Where-Object { $_.EffectiveIndex -eq $Index })
                } else {
                    $verifyIndexString = $Index.ToString()
                    $rowsAtIndex = @($verifyContent | Where-Object { $_.Index -eq $verifyIndexString })
                }
                $matchingRows = @($rowsAtIndex | Where-Object { $_.Path -eq $contentToMatch })
                if ($matchingRows.Count -eq 0) {
                    if ($rowsAtIndex.Count -eq 0) {
                        Write-Error "Cannot rename item. The listing is stale: index $Index no longer exists in the current file. Run 'pp list' again."
                    } else {
                        Write-Error "Cannot rename item. The listing is stale: index $Index was listed as path '$contentToMatch', but the file now has '$($rowsAtIndex[0].Path)' at that index. Run 'pp list' again."
                    }
                    break
                }
                if ($matchingRows.Count -gt 1) {
                    Write-Error "Cannot rename item. Index $Index with path '$contentToMatch' matches $($matchingRows.Count) rows in the current file, so the target is ambiguous. Nothing was renamed. Run 'pp list' again or fix the file."
                    break
                }
                Write-Debug "Rename: Snapshot verified against file (Index $Index, Path '$contentToMatch')."
            }
            # --- Verify Listing Snapshot Against File (Commands, C2 / S-C1) ---
            # Same gate as remove (plan §6 option (a)): the snapshot rows for
            # the target SourceFile, in listing order, correspond one-to-one
            # to the file's valid rows in file order (valid = the 'list -lc'
            # acceptance rule: non-empty CommandScript and CustomName). The
            # target is the k-th valid row, where k is the snapshot row's
            # position among that file's snapshot rows. Confirm its
            # CustomName + CommandScript still match the snapshot before ANY
            # mutation (the old variable removal below included); on any
            # mismatch, refuse and change nothing.
            $commandTargetPosition = -1 # k; set by this verify, used by the rename loop below
            $commandValidRowFilter = {
                $rowProps = $_.PSObject.Properties.Name
                ($rowProps -contains 'CommandScript') -and ($rowProps -contains 'CustomName') -and
                (-not [string]::IsNullOrWhiteSpace($_.CommandScript)) -and (-not [string]::IsNullOrWhiteSpace($_.CustomName))
            }
            if ($renameType -eq 'powerpath_commands') {
                $verifyContent = @()
                try {
                    $verifyImported = Import-Csv -Path $targetDataFile -ErrorAction Stop
                    if ($null -ne $verifyImported) { $verifyContent = @($verifyImported) }
                } catch {
                    Write-Error "Rename: Failed to read/parse target file '$targetDataFile'. Error: $($_.Exception.Message)"
                    break
                }
                $snapshotRowsForFile = @($mappings | Where-Object { $_.SourceFile -eq $targetDataFile })
                for ($pos = 0; $pos -lt $snapshotRowsForFile.Count; $pos++) {
                    if ($snapshotRowsForFile[$pos].Index -eq $Index) { $commandTargetPosition = $pos; break }
                }
                $verifyValidRows = @($verifyContent | Where-Object $commandValidRowFilter)
                if ($commandTargetPosition -lt 0 -or $commandTargetPosition -ge $verifyValidRows.Count) {
                    Write-Error "Cannot rename item. The listing is stale: index $Index no longer exists in the current file. Run 'pp list -lc' again."
                    break
                }
                $verifiedRow = $verifyValidRows[$commandTargetPosition]
                if ($verifiedRow.CustomName.Trim() -ne $customNameToMatch -or $verifiedRow.CommandScript.Trim() -ne $contentToMatch) {
                    Write-Error "Cannot rename item. The listing is stale: index $Index was listed as command '$customNameToMatch', but the file now has '$($verifiedRow.CustomName.Trim())' at that position. Run 'pp list -lc' again."
                    break
                }
                Write-Debug "Rename: Snapshot verified against file (Index $Index, command '$customNameToMatch' at valid-row position $($commandTargetPosition + 1) of '$targetDataFile')."
            }
            # --- End Verify Listing Snapshot ---

            # --- Restart-Divergence Warning (Paths Only) ---
            # In-session, the renamed bookmark variable is set even when an
            # environment variable of the same name exists, but the loader
            # (pp_loader.ps1) SKIPS such a bookmark at startup. State the actual
            # post-restart outcome instead of leaving the divergence silent.
            if ($renameType -eq 'powerpath' -and $null -ne [Environment]::GetEnvironmentVariable($NewName)) {
                Write-Warning "An environment variable named '$NewName' exists. After a restart, the PowerPath loader will skip this bookmark while that environment variable exists, so '`$$NewName' will not be set to '$contentToMatch' in new sessions."
            }
            # --- End Restart-Divergence Warning ---

            # --- Handle Old Variable ---
            $oldVarName = $null
            # Determine the OLD variable name based on type
            if ($renameType -eq 'powerpath_commands') {
                $oldVarName = $oldMapping.CustomName # Commands use CustomName for variable
            } elseif ($renameType -eq 'powerpath') {
                # Paths use VariableInfo.Name primarily
                if ($oldMapping.PSObject.Properties.Name -contains 'VariableInfo' -and $null -ne $oldMapping.VariableInfo -and -not [string]::IsNullOrWhiteSpace($oldMapping.VariableInfo.Name)) {
                    $oldVarName = $oldMapping.VariableInfo.Name
                } elseif (-not [string]::IsNullOrWhiteSpace($oldMapping.CustomName)) { # Fallback to CustomName for paths
                    $oldVarName = $oldMapping.CustomName
                    Write-Warning "Rename: Using CustomName '$oldVarName' as fallback OLD variable name for path Index $Index."
                }
                # Derivation fallback is less reliable for finding variable name, handled if needed during add/list
            }
            Write-Debug "Rename: Identified OLD variable name as '$($oldVarName -replace "'","''")'" # Escape potential single quotes

            # Remove the old global variable only if we found a valid name
            if (-not [string]::IsNullOrWhiteSpace($oldVarName)) {        
                $varToRemove = Get-Variable -Scope Global -Name $oldVarName -ErrorAction SilentlyContinue
                if ($null -ne $varToRemove) {
                    Write-Debug "Removing existing global variable '$oldVarName'."
                    Remove-Variable -Scope Global -Name $oldVarName -Force -ErrorAction SilentlyContinue
                } else {
                    Write-Debug "Old global variable '$oldVarName' not found."
                }
            } else {
                Write-Warning "Could not determine old variable name for Index $Index. Skipping removal."
            }
            # --- End Handle Old Variable ---

            # --- Read, Modify Row, and Save the specific Target File ---
            try {
                # Read the specific target file content
                $targetFileContent = @() # Default to empty array
                if (Test-Path $targetDataFile -PathType Leaf) {
                    try {
                        $importedData = Import-Csv -Path $targetDataFile -ErrorAction Stop
                        if ($null -ne $importedData) { $targetFileContent = @($importedData) }
                    } catch {
                        Write-Error "Rename: Failed to read/parse target file '$targetDataFile'. Error: $($_.Exception.Message)"
                        break
                    }
                } else {
                    # This condition shouldn't be reached due to earlier Test-Path, but safeguard.
                    Write-Error "Rename: Target file '$targetDataFile' not found before read attempt. Cannot perform rename."
                    break
                }

                # Commands (C2): locate the verified row in THIS read - the
                # $commandTargetPosition-th valid row - so the loop below
                # renames exactly that row by object identity, never every
                # stored-Index match.
                $verifiedRenameRow = $null
                if ($renameType -eq 'powerpath_commands') {
                    $validRowsNow = @($targetFileContent | Where-Object $commandValidRowFilter)
                    if ($commandTargetPosition -lt 0 -or $commandTargetPosition -ge $validRowsNow.Count) {
                        Write-Error "Rename: The verified command row at valid-row position $($commandTargetPosition + 1) could not be re-located in '$targetDataFile'. File not modified."
                        break
                    }
                    $verifiedRenameRow = $validRowsNow[$commandTargetPosition]
                }

                # Iterate through the file content and create the updated list
                $updatedFileContent = [System.Collections.Generic.List[object]]::new()
                $updatePerformed = $false
                $indexAsString = $Index.ToString()
                if ($renameType -eq 'powerpath' -and $snapshotHealed) {
                    # Annotate with effective indices so the loop below matches the
                    # verified (healed) row through the same lens as the verify.
                    $null = Resolve-PowerPathRowIndices -Rows $targetFileContent
                }

                foreach ($row in $targetFileContent) {

                    # Check if the current row is the item to rename.
                    # Paths: the verified snapshot row, matched on Index + Path (DP-2b/R14),
                    # so duplicate-Index rows are left untouched. Commands (C2): exactly
                    # the verified row, matched by object identity.
                    # Healed snapshot rows match on EffectiveIndex + Path instead.
                    if ($renameType -eq 'powerpath_commands') {
                        $isRowToRename = [object]::ReferenceEquals($row, $verifiedRenameRow)
                    } elseif ($renameType -eq 'powerpath' -and $snapshotHealed) {
                        $isRowToRename = ($row.PSObject.Properties.Name -contains 'EffectiveIndex') -and ($null -ne $row.EffectiveIndex) -and ($row.EffectiveIndex -eq $Index)
                    } else {
                        $isRowToRename = ($row.PSObject.Properties.Name -contains 'Index') -and ($row.Index -eq $indexAsString)
                    }
                    if ($isRowToRename -and $renameType -eq 'powerpath') {
                        $isRowToRename = ($row.PSObject.Properties.Name -contains 'Path') -and ($row.Path -eq $contentToMatch)
                    }
                    if ($isRowToRename) {

                        # Found the row - create a new object with the NEW CustomName and correct content property
                        $props = @{
                            # <<< MODIFIED: Add original Index from $row safely
                            Index      = if ($row.PSObject.Properties.Name -contains 'Index') { $row.Index } else { Write-Warning "Rename: Original row (CustomName '$($row.CustomName)') missing Index property!"; '' };
                            CustomName = $NewName # Apply the NEW CustomName
                        }
                        
                        if ($renameType -eq 'powerpath_commands') {
                            if ($row.PSObject.Properties.Name -contains 'CommandScript') {
                                $props.CommandScript = $row.CommandScript
                             } else { Write-Warning "Rename: Row Index '$($props.Index)' missing CommandScript!"; $props.CommandScript = ''}
                            # Preserve the row's Condition through the rebuild (R8)
                            if ($row.PSObject.Properties.Name -contains 'Condition') {
                                $props.Condition = $row.Condition
                            }
                        } else { # Must be 'powerpath' type
                             # --- CHANGE (Safer): Assign directly from $row.Path ---
                             if ($row.PSObject.Properties.Name -contains 'Path') {
                                $props.Path = $row.Path
                             } else { Write-Warning "Rename: Row Index '$($props.Index)' missing Path!"; $props.Path = ''}
                             # Add Index property later if re-indexing paths (Original comment)
                        }
                        $updatedFileContent.Add([PSCustomObject]$props)
                        $updatePerformed = $true
                        # Optional: Update Debug message to reflect matching by Index
                        Write-Debug "Rename: Found matching row by Index, created updated object in memory with new CustomName."
                
                    } else {
                        # Not the row to rename - add it unchanged
                        $updatedFileContent.Add($row)
                    }
                } # End foreach ($row in $targetFileContent)

                # Check if we actually found and updated the intended row in the file
                if (-not $updatePerformed) {
                    # If the loop finished and we never found the Index, issue the correct warning
                    Write-Warning "Rename: Could not find row with Index '$Index' within '$targetDataFile'. File not modified."
                    # Consider adding 'break' or 'return' if needed
                }

                # --- Re-index (Paths Only) and Save the Target File Conditionally ---
                # Local variable for re-indexed data, needed ONLY if saving paths AND updating path vars/map later
                $reindexedContentToSave = $null # Reset before conditional population

                # Prepare content for Set-Content based on type
                $csvContent = [System.Collections.Generic.List[string]]::new()

                if ($renameType -eq 'powerpath') {
                    # --- Re-index and Format for PATH file (Index, Path, CustomName) ---
                    $reindexedContentToSave = [System.Collections.Generic.List[object]]::new()
                    $currentIndex = 1
                    # CORRECT: Sort the UPDATED content ($updatedFileContent) before re-indexing
                    foreach ($item in ($updatedFileContent | Sort-Object Path)) { # Assumes items have .Path
                        # Ensure item has required properties before accessing
                        $itemPath = if ($item.PSObject.Properties.Name -contains 'Path') { $item.Path } else { Write-Warning "Missing Path on Index $currentIndex during path reindex"; '' }
                        $itemCustName = if ($item.PSObject.Properties.Name -contains 'CustomName') { $item.CustomName } else { '' }
                        $props = @{ Index = $currentIndex; Path = $itemPath; CustomName = $itemCustName }
                        $reindexedContentToSave.Add([PSCustomObject]$props)
                        $currentIndex++
                    }
                    Write-Debug "Rename: Saving $($reindexedContentToSave.Count) re-indexed path items back to $targetDataFile."

                    $csvContent.Add('"Index","Path","CustomName"') # Header includes Index
                    $reindexedContentToSave | ForEach-Object {
                        # Handle potential $null values during replacement
                        $escapedPath = if ($null -ne $_.Path) { $_.Path -replace '"','""' } else { '' }
                        $escapedName = if ($null -ne $_.CustomName) { $_.CustomName -replace '"','""' } else { '' }
                        $csvContent.Add(('"{0}","{1}","{2}"' -f $_.Index, $escapedPath, $escapedName)) # Format includes Index
                    }

                } elseif ($renameType -eq 'powerpath_commands') {
                    # --- Format for COMMAND file (CommandScript, CustomName) ---
                    # Use $updatedFileContent directly. No re-indexing needed.
                    # Select only needed properties AFTER ensuring they exist
                    # Preserve the Condition column when the source file has one (R8),
                    # mirroring the column decision in 'pp set'. Files without the
                    # column keep the exact three-column output.
                    $hasConditionColumn = ($targetFileContent.Count -gt 0 -and $targetFileContent[0].PSObject.Properties.Name -contains 'Condition')
                    $commandsToSave = @()
                    foreach($item in $updatedFileContent) {
                        $cmdScript = if($item.PSObject.Properties.Name -contains 'CommandScript') { $item.CommandScript } else { Write-Warning "Missing CommandScript during command save prep"; $null }
                        $custName = if($item.PSObject.Properties.Name -contains 'CustomName') { $item.CustomName } else { Write-Warning "Missing CustomName during command save prep"; $null }
                        $cmdCondition = if($item.PSObject.Properties.Name -contains 'Condition') { $item.Condition } else { '' }
                        if ($null -ne $cmdScript -and $null -ne $custName) {
                            $commandsToSave += [PSCustomObject]@{ Index = $item.Index; CommandScript = $cmdScript; CustomName = $custName; Condition = $cmdCondition }
                        }
                    }

                    Write-Debug "Rename: Saving $($commandsToSave.Count) command items back to $targetDataFile."
                    if ($hasConditionColumn) { $csvContent.Add('"Index","CommandScript","CustomName","Condition"') } else { $csvContent.Add('"Index","CommandScript","CustomName"') } # CORRECTED Header
                    $commandsToSave | ForEach-Object { # Iterate through the filtered/selected objects
                        # Handle potential $null values during replacement
                        $indexValue = if ($_.PSObject.Properties.Name -contains 'Index') { $_.Index } else { '' } 
                        $escapedContent = if ($null -ne $_.CommandScript) { $_.CommandScript -replace '"','""' } else { '' }
                        $escapedName = if ($null -ne $_.CustomName) { $_.CustomName -replace '"','""' } else { '' }
                        if ($hasConditionColumn) {
                            $escapedCondition = if ($null -ne $_.Condition) { $_.Condition -replace '"','""' } else { '' }
                            $csvContent.Add(('"{0}","{1}","{2}","{3}"' -f $indexValue, $escapedContent, $escapedName, $escapedCondition))
                        } else {
                            $csvContent.Add(('"{0}","{1}","{2}"' -f $indexValue, $escapedContent, $escapedName)) # Format excludes Index
                        }
                    }
                    # NOTE: $reindexedContentToSave remains $null in this branch, which is correct

                } else {
                    Write-Error "Rename: Cannot determine save format for unknown type '$renameType'."
                    break
                }

                # Write the content array to the file, overwriting completely
                # Use try/catch for the critical file write operation
                try {
                    # Ensure directory exists before writing
                    $targetDir = Split-Path -Path $targetDataFile -Parent
                    if (-not (Test-Path -Path $targetDir -PathType Container)) {
                        Write-Debug "Creating directory: $targetDir"
                        New-Item -Path $targetDir -ItemType Directory -Force -ErrorAction Stop | Out-Null
                    }

                    if ($csvContent.Count -gt 0) { # Check if there's anything to write (at least a header)
                        Write-Debug "Writing $($csvContent.Count) lines to $targetDataFile"
                        # Atomic save (Phase 5): temp file in the same directory, then swap into place
                        Write-PowerPathLinesAtomic -Path $targetDataFile -Lines @($csvContent)
                    } else {
                        # This case means the updated list was empty
                        Write-Warning "Resulting content for $targetDataFile is empty. Clearing file."
                        Write-PowerPathLinesAtomic -Path $targetDataFile -Lines @() # Empty file via swap
                    }
                } catch {
                    Write-Error "Rename: Failed to write content to '$targetDataFile'. Error: $($_.Exception.Message)"
                    break # Exit if file cannot be written
                }
                # --- End Re-index and Conditional Save ---

            # This catch handles errors from the file read/filter/reindex/save process
            } catch {
                Write-Error "Rename: Failed during file processing or saving for '$targetDataFile'. Error: $($_.Exception.Message)"
                break
            }
            # --- END OF FILE PROCESSING BLOCK ---

            # --- Conditional Post-Save Actions ---
            # These actions happen AFTER the file has been successfully saved.

            if ($renameType -eq 'powerpath') {
                # $reindexedContentToSave was calculated during the save step for paths

                # --- Cache Invalidation --- 
                if ($PSBoundParameters.ContainsKey('Debug') -and (-not (Test-Path variable:Global:PowerPath_DataFile))) { Write-Warning "Variable 'Global:PowerPath_DataFile' needed for cache invalidation not found." }
                if ($null -ne $Global:PowerPath_DataFile) { 
                    $groupNameForInvalidation = if ($targetDataFile -ne $Global:PowerPath_DataFile) { [System.IO.Path]::GetFileNameWithoutExtension($targetDataFile) -replace 'pp_list_' } else { 'default' }
                    if ((Test-Path variable:global:PowerPathSizeCache) -and
                        $global:PowerPathSizeCache -is [System.Collections.IDictionary] -and
                        $global:PowerPathSizeCache.ContainsKey($groupNameForInvalidation)) {
                        Write-Debug "Invalidating size cache for group '$groupNameForInvalidation' due to rename operation."
                        $global:PowerPathSizeCache.Remove($groupNameForInvalidation)
                    }
                }

                # --- Update Path Variables ---
                Write-Debug "Updating path variables after rename using re-indexed data..."
                if ($null -ne $reindexedContentToSave) { # Ensure the list exists
                    foreach ($mapping in $reindexedContentToSave) {
                        try { # Add inner try/catch for robustness
                            $varInfo = Get-PowerPathVariableInfo -Path $mapping.Path -PathIndex $mapping.Index -CustomName $mapping.CustomName
                            $mappingObj = [PSCustomObject]@{ Path = $mapping.Path; VariableInfo = $varInfo }
                            Set-PowerPathGlobalVariable -Mapping $mappingObj
                        } catch {
                            Write-Warning "Rename: Failed to update global variable for Index $($mapping.Index) ('$($mapping.CustomName)' / '$($mapping.Path)'). Error: $($_.Exception.Message)"
                        }
                    }
                } else { Write-Warning "Rename: Re-indexed content for variable update was null (This shouldn't happen for paths)." }

                # --- Update Global Map Cache ---
                if ($null -ne $Global:PowerPath_DataFile -and ($targetDataFile -eq $Global:PowerPath_DataFile)) { 
                    if ($null -ne $reindexedContentToSave){
                        # Create a new list from the reindexed objects, ensuring VariableInfo is populated
                        $updatedGlobalMappings = [System.Collections.Generic.List[object]]::new()
                        $reindexedContentToSave | ForEach-Object {
                            try { # Add inner try/catch
                                $varInfo = Get-PowerPathVariableInfo -Path $_.Path -PathIndex $_.Index -CustomName $_.CustomName
                                $updatedGlobalMappings.Add([PSCustomObject]@{ Index=$_.Index; Path=$_.Path; CustomName=$_.CustomName; VariableInfo=$varInfo })
                            } catch { Write-Warning "Rename: Failed to get VariableInfo for global map update for Index $($_.Index)." }
                        }
                        $global:powerpathMappings = $updatedGlobalMappings
                        Write-Debug "Updated global:powerpathMappings for default list."
                    } else { Write-Warning "Rename: Re-indexed content for global map update was null."}
                }
                # --- End Update Global Map Cache ---

            } elseif ($renameType -eq 'powerpath_commands') {
                # --- Create NEW Command Variable ---
                # CORRECTED: Uses $oldValue which was derived from CommandScript earlier
                Write-Debug "Setting NEW command variable '$NewName'."
                if (-not [string]::IsNullOrWhiteSpace($NewName) -and (Test-IsValidVariableName -Name $NewName)) {
                    if (-not [string]::IsNullOrWhiteSpace($oldValue)) { # $oldValue holds the original CommandScript string
                        try {
                            $scriptBlock = [ScriptBlock]::Create($oldValue)
                            Set-Variable -Scope Global -Name $NewName -Value $scriptBlock -Force -Option AllScope -ErrorAction Stop
                            Write-Debug "Successfully set new command variable '$NewName'."
                        } catch { Write-Warning "Failed to set new command variable '$NewName'. Error: $($_.Exception.Message)"}
                    } else { Write-Warning "Cannot set new command variable '$NewName' because original command content was empty."}
                } else { Write-Warning "New name '$NewName' is invalid. Cannot set new variable."}
                # --- End Create NEW Command Variable ---
            }
            # --- End Conditional Post-Save Actions ---

            # --- Final Success Message ---
            # Determine group name from file path
            $groupName = $null
            $fileNameNoExt = [System.IO.Path]::GetFileNameWithoutExtension($targetDataFile)
            if ($fileNameNoExt -eq 'pp_commands' -or $fileNameNoExt -eq 'pp_list') {
                $groupName = $null # Indicate default list
            } elseif ($fileNameNoExt -match '^pp_(?:list|commands)_(.+)$') {
                $groupName = $Matches[1]
            }
            $groupMsg = if ($null -ne $groupName) { "in group '$groupName'" } else { 'in default list' }

            # Determine item type for message
            $itemType = if ($renameType -eq 'powerpath_commands') { 'command' } else { 'path' }
            # Prefer the computed old variable name ($oldVarName: VariableInfo.Name,
            # falling back to CustomName) so leaf-derived bookmarks print their real
            # original name instead of "(Original Name Unknown)". For commands
            # $oldVarName IS the CustomName, so command messages are unchanged.
            $oldNameForMsg = if (-not [string]::IsNullOrEmpty($oldVarName)) { "'$oldVarName'" } elseif (-not [string]::IsNullOrEmpty($customNameToMatch)) { "'$customNameToMatch'" } else { "(Original Name Unknown)" }
            Write-Host "Renamed $itemType index $Index ($oldNameForMsg) to '$NewName' $groupMsg"
            # --- End Output Message ---

        # This is the main Try block's catch
        } catch {
            Write-Error "Rename: An unexpected error occurred: $($_.Exception.Message)"
            # Optionally add stack trace for debugging: Write-Error ($PSItem | Format-List -Force | Out-String)
            break
        }
        #endregion RENAME COMMAND
    } 
    'run' {
        # -------------------------------------------------------------
        # Command Object Structure (Blueprint)
        # -------------------------------------------------------------
        # This defines the standard object structure we will use to store
        # the outcome of executing each command.
        #
        # [PSCustomObject]@{
        #     OriginalIndex   = $index # Integer: 1-based index from the original CSV
        #     ListName        = $listName # String: Name of the command list
        #     CommandString   = $commandString # String: The actual command executed
        #     CustomName      = $customName # String: User-defined name or CommandString
        #     RuntimeIndex    = 1 # Integer: Which iteration this is (for future -Repeat feature, defaults to 1)
        #     Status          = 'NotRun' | 'Success' | 'Failure' | 'Skipped' # String: Execution outcome
        #     StartTime       = $null # DateTime: When execution started
        #     EndTime         = $null # DateTime: When execution finished
        #     Duration        = $null # TimeSpan: Total execution time
        #     Output          = $null # String[] or String: Captured StdOut/StdErr
        #     ErrorRecord     = $null # System.Management.Automation.ErrorRecord: Error details if Status='Failure'
        #     ExecutedInParallel = $false # Boolean: Whether it ran via ForEach-Object -Parallel
        # }
        # -------------------------------------------------------------

        #region RUN COMMAND
        Write-Debug "DEBUG: Run command detected. Set: $($PSCmdlet.ParameterSetName)"
        # --- -WhatIf Honesty Guard ---
        # pp run has no dry-run mode, and -WhatIf is not a real parameter of
        # this script (no SupportsShouldProcess), so the binder drops it into
        # $RemainingArgs: '-WhatIf' as-is, and '-WhatIf:$false' split as
        # '-WhatIf:' + 'False'. Detect it there and refuse loudly instead of
        # silently executing the plan. A ':$false' form is stripped and the
        # run proceeds normally, exactly as if -WhatIf had not been passed.
        if ($RemainingArgs) {
            $whatIfFalseIndex = -1
            $whatIfRefuse = $false
            for ($wi = 0; $wi -lt $RemainingArgs.Count; $wi++) {
                if ($RemainingArgs[$wi] -ieq '-WhatIf') { $whatIfRefuse = $true }
                elseif ($RemainingArgs[$wi] -ieq '-WhatIf:') {
                    if ((($wi + 1) -lt $RemainingArgs.Count) -and ($RemainingArgs[$wi + 1] -ieq 'False')) {
                        if ($whatIfFalseIndex -lt 0) { $whatIfFalseIndex = $wi }
                    } else { $whatIfRefuse = $true }
                }
            }
            if ($whatIfRefuse) {
                Write-Error "pp run does not support -WhatIf: there is no dry-run mode, and no commands were executed. Remove -WhatIf to run the plan for real."
                break
            }
            if ($whatIfFalseIndex -ge 0) {
                $keptArgs = [System.Collections.Generic.List[string]]::new()
                for ($wi = 0; $wi -lt $RemainingArgs.Count; $wi++) {
                    if ($wi -eq $whatIfFalseIndex -or $wi -eq ($whatIfFalseIndex + 1)) { continue }
                    $keptArgs.Add($RemainingArgs[$wi])
                }
                $RemainingArgs = [string[]]$keptArgs
            }
        }
        # --- -Confirm Honesty Guard ---
        # Same swallow, same idiom as -WhatIf above: pp run has no
        # confirmation prompt, and -Confirm is not a real parameter of this
        # script (no SupportsShouldProcess), so the binder drops it into
        # $RemainingArgs: '-Confirm' as-is, and '-Confirm:$false' split as
        # '-Confirm:' + 'False'. Detect it there and refuse loudly instead of
        # silently executing the plan. A ':$false' form means "don't prompt"
        # in PowerShell, which is exactly what pp run already does, so the
        # pair is stripped and the run proceeds normally, exactly as if
        # -Confirm had not been passed.
        if ($RemainingArgs) {
            $confirmFalseIndex = -1
            $confirmRefuse = $false
            for ($ci = 0; $ci -lt $RemainingArgs.Count; $ci++) {
                if ($RemainingArgs[$ci] -ieq '-Confirm') { $confirmRefuse = $true }
                elseif ($RemainingArgs[$ci] -ieq '-Confirm:') {
                    if ((($ci + 1) -lt $RemainingArgs.Count) -and ($RemainingArgs[$ci + 1] -ieq 'False')) {
                        if ($confirmFalseIndex -lt 0) { $confirmFalseIndex = $ci }
                    } else { $confirmRefuse = $true }
                }
            }
            if ($confirmRefuse) {
                Write-Error "pp run does not support -Confirm: there is no confirmation prompt, and no commands were executed. Remove -Confirm to run the plan."
                break
            }
            if ($confirmFalseIndex -ge 0) {
                $keptArgs = [System.Collections.Generic.List[string]]::new()
                for ($ci = 0; $ci -lt $RemainingArgs.Count; $ci++) {
                    if ($ci -eq $confirmFalseIndex -or $ci -eq ($confirmFalseIndex + 1)) { continue }
                    $keptArgs.Add($RemainingArgs[$ci])
                }
                $RemainingArgs = [string[]]$keptArgs
            }
        }
        # --- Get Inputs from Parameters ---
        $inputsToResolve = [System.Collections.Generic.List[string]]::new()
        if ($PSBoundParameters.ContainsKey('CmdListName')) {
            foreach ($item in $CmdListName) {
                 $inputsToResolve.AddRange([string[]]@($item -split ',' | ForEach-Object { $_.Trim() } | Where-Object { -not [string]::IsNullOrWhiteSpace($_) }))
            }
        }
        elseif ($RemainingArgs -and $RemainingArgs.Count -gt 0) {
            Write-Warning "Using positional argument '$($RemainingArgs[0])' for command list name(s), CSV path(s), or command variable name(s). Consider using the -cmd parameter."
            $inputsToResolve.AddRange([string[]]@($RemainingArgs[0] -split ',' | ForEach-Object { $_.Trim() } | Where-Object { -not [string]::IsNullOrWhiteSpace($_) }))
        }

        if ($inputsToResolve.Count -eq 0) {
            Write-Error "Missing mandatory parameter/argument: List Name(s), CSV Path(s), or Command Variable Name(s) for 'run' command. Use -cmd <input> or provide one positionally."
            break
        }
        # --- End Get Inputs ---

        # --- Determine Iteration Count ---
        $iterationCount = 1
        if ($PSBoundParameters.ContainsKey('RunTimeIteration')) {
            if ($RunTimeIteration -ge 1) {
                $iterationCount = $RunTimeIteration
                Write-Verbose "Command iteration count set to $iterationCount."
            } else {
                Write-Warning "Invalid -RunTimeIteration value ($RunTimeIteration). Must be 1 or greater. Defaulting to 1."
            }
        }
        # --- End Determine Iteration Count ---

        # --- Resolve Inputs into Actions ---
        $actionsToPerform = [System.Collections.Generic.List[object]]::new()
        $commandsFolder = $Global:PowerPath_CommandDataDir # Use global variable

        foreach ($item in ($inputsToResolve | Select-Object -Unique)) {
             # --- (Existing Input Resolution Logic - Creates $actionsToPerform) ---
             # (Includes checks for direct path, command var, list file, ambiguity prompt)
            Write-Debug "Resolving input: '$item'"
            $isListFile = $false; $isCommandVar = $false; $isDirectPath = $false
            $resolvedPath = $null; $commandVarObject = $null; $actionType = 'skip'
            # 1. Direct Path Check
            if (Test-Path -LiteralPath $item -PathType Leaf -IsValid) {
                try {
                    $resolvedPath = (Resolve-Path -LiteralPath $item -ErrorAction Stop).ProviderPath
                    if ($resolvedPath -like '*.csv') { $isDirectPath = $true; Write-Debug "- Resolved as direct file path: $resolvedPath" }
                    else { Write-Warning "Direct path '$item' provided is not a CSV file. Skipping."; $resolvedPath = $null }
                } catch { Write-Verbose "Path '$item' exists but could not be resolved. Error: $($_.Exception.Message)." }
            }
            # 2. Command Variable Check
            if (-not $isDirectPath) {
                $var = Get-Variable -Name $item -Scope Global -ErrorAction SilentlyContinue
                if ($null -ne $var -and $var.Description -eq 'PowerPathCommandVar') { $isCommandVar = $true; $commandVarObject = $var; Write-Debug "- Found matching command variable: `$${item}" }
            }
            # 3. List File Check
            if (-not $isDirectPath) {
                $constructedPath = Join-Path -Path $commandsFolder -ChildPath "pp_commands_$($item).csv"
                if (Test-Path -LiteralPath $constructedPath -PathType Leaf) { $isListFile = $true; $resolvedPath = $constructedPath; Write-Debug "- Found matching list file: $resolvedPath" }
            }
            # 4. Determine Action
            if ($isListFile -and $isCommandVar) {
                $userChoice = Resolve-AmbiguousRunInput -InputName $item; $actionType = $userChoice
                if($actionType -eq 'skip'){ Write-Host "Skipping ambiguous input '$item'." -ForegroundColor Yellow }
            } elseif ($isListFile) { $actionType = 'list'
            } elseif ($isCommandVar) { $actionType = 'command'
            } elseif ($isDirectPath) { $actionType = 'list'
            } else { $actionType = 'skip'; Write-Warning "Could not resolve '$item'... Skipping." }
            # 5. Add Action
            if ($actionType -ne 'skip') {
                $action = @{ Input = $item; Type = $actionType }
                if ($actionType -eq 'list') { $action.Path = $resolvedPath }
                if ($actionType -eq 'command') { $action.Variable = $commandVarObject }
                $actionsToPerform.Add([PSCustomObject]$action)
                Write-Debug "- Added action: Type='$actionType', Input='$item'"
            }
             # --- (End of Input Resolution Snippet) ---
        } # End foreach $item

        if ($actionsToPerform.Count -eq 0) {
            Write-Error "No valid command lists, CSV files, or command variables found to process after resolving inputs."
            break
        }
        # --- End Resolve Inputs ---

        # --- Main Execution ---
        
        $allResultsByList = @{} # For final report
        $script:StopPPRun = $false # Reset stop flag for this run
        
        # Determine if this is a single command variable run
        $isSingleCommandRun = $false
        if ($actionsToPerform.Count -eq 1 -and $actionsToPerform[0].Type -eq 'command') {
            $isSingleCommandRun = $true
        }
        Write-Debug "Is single command run? $isSingleCommandRun"

        try { # Outer Try for Env Var cleanup
            $env:PP_IS_NESTED_RUN = 'true'
            Write-Debug "Setting PP_IS_NESTED_RUN for run command."

            # Capture caller's global variables ONCE if needed
            $callerVars = $null
            if ($GlobalVariableAccess) {
                 Write-Debug "Capturing global variables for GVA..."
                 $globalVars = Get-Variable -Scope Global | Where-Object { $_.Options -notmatch 'Constant|ReadOnly' -and $_.Name -notmatch '^(psculture|psuisulture|psversiontable|error|host|pid|home|_|args|this|Maximum.*|Minimum.*|True|False|Null|pwd)$'}
                 $callerVars = $globalVars # Simple reference for now
                 Write-Debug "Captured $($callerVars.Count) global variables."
                 if ($callerVars.Count -gt 100) { Write-Verbose "Processing with $($callerVars.Count) global variables accessible may impact performance." }
            }

            # --- Main Action Execution Loop ---
            foreach ($action in $actionsToPerform) {

                $listName = if ($action.Type -eq 'list') {
                    [System.IO.Path]::GetFileNameWithoutExtension($action.Path).Replace('pp_commands_', '')
                } else { # command type
                    "Command:$($action.Variable.Name)"
                }

                if (-not $isSingleCommandRun) {
                    Write-Host "`n--- Processing $($action.Type): '$($action.Input)' ---" -ForegroundColor Cyan
                }

                if ($script:StopPPRun) {
                    Write-Host "Skipping $($action.Type) '$($action.Input)' because BreakOnError was triggered earlier." -ForegroundColor Yellow
                    continue
                }

                # --- Prepare the list of CommandInfo objects for this action ---
                $commandsToExecute = [System.Collections.Generic.List[PSCustomObject]]::new()
                $listTotalPotentialCommands = 0
                $listPreparationError = $false

                try { # Wrap preparation in try/catch
                    if ($action.Type -eq 'list') {
                        $commandsCsvPath = $action.Path
                        if (-not (Test-Path -Path $commandsCsvPath -PathType Leaf)) {
                             Write-Error "Command list file not found: '$commandsCsvPath'. Skipping list '$listName'."
                             $listPreparationError = $true
                        } else {
                            $rawCommandsFromCsv = Import-Csv -LiteralPath $commandsCsvPath -ErrorAction Stop
                            $listTotalPotentialCommands = $rawCommandsFromCsv.Count
                            Write-Verbose "Processing $listTotalPotentialCommands rows from $commandsCsvPath"
                            $commandInfoObjects = [PSCustomObject[]]@(
                                $rawCommandsFromCsv | ForEach-Object -Begin { $script:csvIdx = 0 } -Process {
                                     $script:csvIdx++
                                     $commandContent = if($_.PSObject.Properties.Name -contains 'CommandScript'){$_.CommandScript}else{$null}
                                     $customName = if($_.PSObject.Properties.Name -contains 'CustomName'){$_.CustomName}else{$null}
                                     $conditionText = if($_.PSObject.Properties.Name -contains 'Condition'){$_.Condition}else{$null}
                                     if (-not [string]::IsNullOrWhiteSpace($commandContent)) {
                                    
                                        [PSCustomObject]@{
                                            OriginalIndex = $script:csvIdx
                                            ListName = $listName
                                            CommandString = $commandContent
                                            CustomName = if (-not [string]::IsNullOrWhiteSpace($customName)){$customName}else{"[Cmd#$($script:csvIdx)]"}
                                            Condition = $conditionText
                                            RuntimeIndex = 1
                                            ExecutedInParallel = $false 
                                        }
                                     } else { Write-Verbose "Skipping empty/missing command content at original index $script:csvIdx in $listName" }
                                 }
                            )
                            if ($null -ne $commandInfoObjects) { $commandsToExecute.AddRange($commandInfoObjects) }
                            Write-Debug "DEBUG: Prepared commandsToExecute list from CSV. Count = $($commandsToExecute.Count)"
                            if ($commandsToExecute.Count -eq 0 -and $listTotalPotentialCommands -gt 0) { Write-Warning "DEBUG: commandsToExecute is EMPTY, but CSV had $listTotalPotentialCommands rows. Check CommandScript column content/header." }
                        }

                    } elseif ($action.Type -eq 'command') {
                        $commandVar = $action.Variable
                        $scriptBlockToRun = $commandVar.Value
                        if ($scriptBlockToRun -isnot [ScriptBlock]) {
                             Write-Error "Variable `$$($commandVar.Name) does not contain a valid ScriptBlock. Skipping command '$listName'."
                             $listPreparationError = $true
                        } else {
                            $listTotalPotentialCommands = 1
                            $commandsToExecute.Add([PSCustomObject]@{ OriginalIndex=1; ListName=$listName; CommandString=$scriptBlockToRun.ToString(); CustomName=$commandVar.Name; RuntimeIndex=1; ExecutedInParallel=$false })
                            Write-Debug "DEBUG: Prepared single command to execute: $($commandsToExecute[0].CustomName)"
                        }
                    }

                    if ($listPreparationError) { continue }

                } catch { Write-Error "Error preparing commands for '$($action.Input)': $($_.Exception.Message)"; continue }
                # --- End Preparation ---

                # --- Execute the Prepared Commands ---
                if ($commandsToExecute.Count -gt 0) {
                    $currentListResults = [System.Collections.Generic.List[PSCustomObject]]::new()
                    $listSuccessCount = 0; $listFailCount = 0; $listSkipBreakCount = 0; $listSkipConditionCount = 0
                    $stopwatchAction = [System.Diagnostics.Stopwatch]::StartNew()

                    try { # Wrap execution logic
                        for ($iter = 1; $iter -le $iterationCount; $iter++) {
                            if ($script:StopPPRun) { $listSkipCount += ($commandsToExecute.Count - $listSuccessCount - $listFailCount); break }
                            if ($iterationCount -gt 1) { Write-Host "--- Starting Iteration $iter/$iterationCount for '$listName' ---" -ForegroundColor Gray }

                            $runInParallel = $Parallel -and ($action.Type -eq 'list') -and ($commandsToExecute.Count -gt 1)

                            if (-not $runInParallel) {
                                #region --- Sequential Execution ---
                                Write-Debug "Executing $($commandsToExecute.Count) command(s) sequentially for '$listName' (Iteration $iter)..."
                                $cmdIdx = 0
                                # --- Define output control vars ONCE per command ---
                                # $isSingleCommandRun was determined before the action loop
                                # Determine if live output should be shown for this specific command
                                $showLiveOutput = (-not $isSingleCommandRun) -or ($VerbosePreference -ne 'SilentlyContinue')
                                # ---------------------------------------------------
                                foreach ($cmdInfo in $commandsToExecute) {
                                     $cmdIdx++
                                     if ($script:StopPPRun) { 
                                        $listSkipBreakCount++ # Use specific counter
                                        # Create a basic skipped result for reporting
                                        $skippedResult = $cmdInfo | Select-Object *
                                        # --- FIX: Add standard result properties before setting ---
                                        $skippedResult | Add-Member -MemberType NoteProperty -Name Status       -Value 'Skipped' -Force # Set the correct status
                                        $skippedResult | Add-Member -MemberType NoteProperty -Name StartTime    -Value $null -Force
                                        $skippedResult | Add-Member -MemberType NoteProperty -Name EndTime      -Value $null -Force
                                        $skippedResult | Add-Member -MemberType NoteProperty -Name Duration     -Value ([TimeSpan]::Zero) -Force
                                        $skippedResult | Add-Member -MemberType NoteProperty -Name Output       -Value $null -Force
                                        $skippedResult | Add-Member -MemberType NoteProperty -Name ErrorRecord  -Value 'Skipped due to BreakOnError' -Force
                                        # --- END FIX ---
                                        $currentListResults.Add($skippedResult)
                                        continue # Skip to next command
                                    }
                                     $cmdInfo.RuntimeIndex = $iter
                                     $cmdInfo.ExecutedInParallel = $false
                                     
                                    # --- >>>  Condition Evaluation Logic (Handles Variables & Lists) <<< ---
                                    $shouldRun = $true # Default assumption
                                    $conditionEvaluationError = $null
                                    $conditionString = $null
                                    $evaluatedViaPattern = $false # Flag to see if we handled it via {$VarName}

                                    # --- Step 1: Get the Condition String Source ---
                                    if ($action.Type -eq 'list') {
                                        # For lists, the condition comes directly from the CSV row data (if exists)
                                        if ($cmdInfo.PSObject.Properties.Name -contains 'Condition') {
                                            $conditionString = $cmdInfo.Condition
                                            Write-Verbose "[$cmdIdx] Found Condition property from list item '$($cmdInfo.CustomName)'."
                                        } else {
                                            Write-Verbose "[$cmdIdx] No Condition property found for list item '$($cmdInfo.CustomName)'."
                                            $conditionString = $null # Ensure it's null if property missing
                                        }
                                    } elseif ($action.Type -eq 'command') {
                                        # For command variables, look up the condition in the DEFAULT CSV
                                        Write-Verbose "[$cmdIdx] Action type is 'command' for '$($cmdInfo.CustomName)', looking up condition in default CSV..."
                                        $defaultCsvPath = $Global:PowerPath_DefaultCommandFile
                                        if (Test-Path -LiteralPath $defaultCsvPath -PathType Leaf) {
                                            try {
                                                $defaultCommands = Import-Csv -LiteralPath $defaultCsvPath -ErrorAction SilentlyContinue # Suppress import errors
                                                if ($null -ne $defaultCommands) {
                                                    $csvEntry = $defaultCommands | Where-Object { $_.CustomName -ceq $cmdInfo.CustomName } # Case-sensitive match
                                                    if ($null -ne $csvEntry -and $csvEntry.PSObject.Properties.Name -contains 'Condition') {
                                                        $conditionString = $csvEntry.Condition # Get condition from default CSV
                                                        Write-Verbose "[$cmdIdx] Found matching entry with condition in default CSV for '$($cmdInfo.CustomName)'."
                                                    } else {
                                                        Write-Verbose "[$cmdIdx] No matching entry or condition column found in default CSV for '$($cmdInfo.CustomName)'."
                                                    }
                                                }
                                            } catch {
                                                Write-Warning "Error reading or parsing default command CSV '$defaultCsvPath' while checking condition for variable '$($cmdInfo.CustomName)': $($_.Exception.Message)"
                                                # Continue, $conditionString remains null
                                            }
                                        } else {
                                            Write-Verbose "[$cmdIdx] Default command CSV not found at '$defaultCsvPath'."
                                        }
                                    } # End getting condition string source

                                    # --- Step 2: Evaluate the obtained Condition String (if any) ---
                                    if (-not [string]::IsNullOrWhiteSpace($conditionString)) {
                                        # First, check for {$VarName} pattern
                                        if ($conditionString -match '^{\s*\$([a-zA-Z_][a-zA-Z0-9_]*)\s*}$') {
                                            $variableName = $Matches[1]
                                            Write-Verbose "[$cmdIdx] Condition string '$conditionString' matches variable pattern for `$${variableName}."
                                            $variable = Get-Variable -Name $variableName -Scope Global -ErrorAction SilentlyContinue
                                            if ($null -ne $variable -and $variable.Description -eq 'PowerPathCommandVar') {
                                                # Execute the PP Variable
                                                Write-Verbose "[$cmdIdx] Variable `$${variableName}` is a PowerPathCommandVar. Executing..."
                                                try {
                                                    $result = & $variable.Value
                                                    $shouldRun = [bool]$result
                                                    $evaluatedViaPattern = $true
                                                    Write-Verbose "[$cmdIdx] PP Variable execution result: $result -> shouldRun: $shouldRun"
                                                } catch { $shouldRun = $false; $conditionEvaluationError = $_.Exception.Message; $evaluatedViaPattern = $true; }
                                            } else {
                                                Write-Verbose "[$cmdIdx] Variable `$${variableName}` not found or not PPVar. Evaluating as standard PS."
                                                # Fall through to standard evaluation below
                                            }
                                        } # End {$VarName} check

                                        # If not handled by pattern, evaluate as standard PowerShell
                                        if (-not $evaluatedViaPattern) {
                                            Write-Verbose "[$cmdIdx] Evaluating condition as standard PowerShell: $conditionString"
                                            try {
                                                $condBlock = [ScriptBlock]::Create($conditionString)
                                                $result = $condBlock.InvokeReturnAsIs()
                                                $shouldRun = [bool]$result
                                                Write-Verbose "[$cmdIdx] Standard PS condition result: $result -> shouldRun: $shouldRun"
                                            } catch { $shouldRun = $false; $conditionEvaluationError = $_.Exception.Message; }
                                        }
                                    } else {
                                        # Condition string was empty/null from source, default to run
                                        $shouldRun = $true
                                        Write-Verbose "[$cmdIdx] No condition string found or string was empty, defaulting to run."
                                    } # End condition evaluation
                                    
                                    # Store the final results of the evaluation IF a condition existed initially.
                                    if (-not [string]::IsNullOrWhiteSpace($cmdInfo.Condition) -or ($action.Type -eq 'command' -and -not [string]::IsNullOrWhiteSpace($conditionString))) {
                                        # This checks if a condition was originally present either in the CSV row OR retrieved for a command variable.
                                        # We store the OUTCOME ($shouldRun, $conditionEvaluationError) and the original string ($conditionString).
                                        Write-Verbose "Verbose: Adding/Updating Condition Props on cmdInfo for '$($cmdInfo.CommandString)' | CondStr='$conditionString' | ShouldRun='$shouldRun'"

                                        $cmdInfo | Add-Member -MemberType NoteProperty -Name ConditionString    -Value $conditionString -Force
                                        $cmdInfo | Add-Member -MemberType NoteProperty -Name ConditionResult    -Value $shouldRun       -Force # Use the final $shouldRun
                                        $cmdInfo | Add-Member -MemberType NoteProperty -Name ConditionEvalError -Value $conditionEvaluationError -Force # Use the final $conditionEvaluationError
                                    } else {
                                        # Ensure properties are removed if no condition was ever present for this cmdInfo
                                        # (Prevents carrying over properties if $cmdInfo object was reused - safer)
                                        if ($cmdInfo.PSObject.Properties.Name -contains 'ConditionString')    { $cmdInfo.PSObject.Properties.Remove('ConditionString'); Write-Host "DEBUG: Removing CondStr from cmdInfo for '$($cmdInfo.CommandString)'" -ForegroundColor DarkGray }
                                        if ($cmdInfo.PSObject.Properties.Name -contains 'ConditionResult')    { $cmdInfo.PSObject.Properties.Remove('ConditionResult') }
                                        if ($cmdInfo.PSObject.Properties.Name -contains 'ConditionEvalError') { $cmdInfo.PSObject.Properties.Remove('ConditionEvalError') }
                                    }
                                    
                                    # --- Skip Handling (uses $shouldRun determined above) ---
                                    if (-not $shouldRun) {
                                        $listSkipConditionCount++
                                        # Create the skipped result object (using Add-Member fix)
                                        $skippedResult = $cmdInfo | Select-Object *
                                        $skippedResult | Add-Member -MemberType NoteProperty -Name Status       -Value 'SkippedCondition' -Force
                                        $skippedResult | Add-Member -MemberType NoteProperty -Name ErrorRecord  -Value $conditionEvaluationError -Force
                                        $skippedResult | Add-Member -MemberType NoteProperty -Name ConditionString -Value $conditionString -Force
                                        $skippedResult | Add-Member -MemberType NoteProperty -Name ConditionResult -Value $false -Force
                                        # --- Handle skip result (Store or Print) ---
                                        $finalResultObject = $skippedResult # Assign the skipped result
                                        if ($isSingleCommandRun) {
                                            Format-SingleCommandOutputLine -Result $finalResultObject
                                            $script:StopPPRun = $true
                                        } else {
                                            $currentListResults.Add($finalResultObject)
                                        }
                                        # --- End skip result handling ---
                                        $skippedResult = $null # Clear var

                                        # $isSingleCommandAction = ($action.Type -eq 'command')
                                        # $showOutput = (-not $isSingleCommandAction) -or ($VerbosePreference -ne 'SilentlyContinue') # Keep visibility logic if desired
                                        if ($showLiveOutput) {
                                            # Determine color: Yellow if evaluation failed, Red if condition was just false
                                            $conditionColor = if ($null -ne $conditionEvaluationError) { 'Yellow' } else { 'Red' }
                                            # Write the line using CommandString and the condition string
                                            Write-Host "[$cmdIdx] Skipping > [$($cmdInfo.CommandString)] - " -NoNewline -ForegroundColor Gray # Main part is Gray
                                            Write-Host "{$($conditionString)}" -ForegroundColor $conditionColor # Condition colored Red/Yellow
                                            # If there was an error evaluating, show it as a warning
                                            if ($null -ne $conditionEvaluationError) {
                                                Write-Warning "Condition evaluation failed: $conditionEvaluationError"
                                            }
                                        }
                                        # --- End Ideal Skip Output ---

                                        continue # Skip to the next command in the foreach loop
                                    }
                                    # --- <<< END CORRECTED Condition Evaluation Logic <<< ---
                                     # --- Execute If Not Skipped ---

                                    # --- Ideal Output: Step 2: Print Running Line ---
                                    # $isSingleCommandAction = ($action.Type -eq 'command')
                                    # $showOutput = (-not $isSingleCommandAction) -or ($VerbosePreference -ne 'SilentlyContinue') # Visibility logic
                                    if ($showLiveOutput) {
                                        # Use CommandString, no status icon or time here
                                        Write-Host "[$cmdIdx] Running > [$($cmdInfo.CommandString)]..."
                                    }
                                    # --- End Step 2 ---

                                    # --- Execute the Command (Invoke-CommandTracked captures output) ---
                                    # Ensure Invoke-CommandTracked captures StdOut/StdErr into $cmdResult.Output
                                    $invokeParams = @{ CommandInfo = $cmdInfo; CaptureOutput = $true; Strict = [bool]$Strict }
                                    $cmdResult = Invoke-CommandTracked @invokeParams
                                    # --- End Execution ---

                                    # --- Ideal Output: Step 3: Print Captured Output/Error ---
                                    if ($showLiveOutput) {
                                        if (-not [string]::IsNullOrWhiteSpace($cmdResult.Output)) {
                                            # Write the captured output directly
                                            if ($cmdResult.Output -is [array]) {
                                                $cmdResult.Output | ForEach-Object { Write-Host "    $_" } # Indent array lines
                                           } else {
                                                Write-Host "    $($cmdResult.Output)" # Indent single line/object
                                           }
                                           Write-Host "" # Keep the blank line after output
                                        }
                                        # If it failed but output was empty, show the ErrorRecord
                                        if ($cmdResult.Status -eq 'Failure' -and [string]::IsNullOrWhiteSpace($cmdResult.Output) -and $null -ne $cmdResult.ErrorRecord) {
                                            Write-Warning ($cmdResult.ErrorRecord | Out-String).Trim()
                                        }
                                        # Optional: Add spacing if output was displayed
                                        # if (-not [string]::IsNullOrWhiteSpace($cmdResult.Output)) { Write-Host "" }
                                    }
                                    # --- End Step 3 ---

                                    # --- Update Counters and Handle BreakOnError ---
                                    if ($cmdResult.Status -eq 'Success') {
                                        $listSuccessCount++
                                    } else { # Failure
                                        $listFailCount++
                                        # If it failed, *now* check BreakOnError (original logic is fine)
                                        if ($BreakOnError) {
                                            Write-Warning "BreakOnError triggered by command failure (Name: '$($cmdInfo.CustomName)', Index: $cmdIdx in $listName)."
                                            $script:StopPPRun = $true
                                        }
                                    }
                                    # --- End Conditional Output ---
                                    
                                    # --- Handle execution result (Store or Print) ---
                                    $finalResultObject = $cmdResult # Assign the executed result
                                    if ($isSingleCommandRun) {
                                        Format-SingleCommandOutputLine -Result $finalResultObject
                                        # $script:StopPPRun = $true
                                    } else {
                                        $currentListResults.Add($finalResultObject)
                                        # Print live output only if storing for list report
                                        # if ($showLiveOutput) {
                                        #     # if (-not [string]::IsNullOrWhiteSpace($cmdResult.Output)) {
                                        #     #     Write-Host $cmdResult.Output
                                        #     #     Write-Host ""
                                        #     # }
                                        #     if ($cmdResult.Status -eq 'Failure' -and [string]::IsNullOrWhiteSpace($cmdResult.Output) -and $null -ne $cmdResult.ErrorRecord) {
                                        #         Write-Warning ($cmdResult.ErrorRecord | Out-String).Trim()
                                        #     }
                                        # }
                                    }
                                    # --- End execution result handling ---
                                    $cmdResult = $null # Clear var

                                    # Do NOT break here on StopPPRun (BreakOnError): let the
                                    # foreach continue so the StopPPRun check at the top of
                                    # the loop records every unreached command as Skipped
                                    # in the report instead of dropping it silently (C11).
                                    } # End foreach cmdInfo (sequential)
                                    #endregion Sequential
                            } else {
                                #region Parallel Execution (Integrated from User's Previous Version) ---
                                Write-Debug "Starting parallel execution for list '$listName' with $($commandsToExecute.Count) commands using Invoke-CommandTracked"
                                $sync = [Hashtable]::Synchronized(@{ Break = $false })
                                $parallelContext = [PSCustomObject]@{
                                    GlobalVariableAccess = $GlobalVariableAccess
                                    BreakOnError         = $BreakOnError
                                    Strict               = [bool]$Strict
                                    Sync                 = $sync
                                    GlobalVars           = if ($GlobalVariableAccess) { $callerVars } else { $null } # Use captured $callerVars
                                }
                                # Mark commands for parallel execution (for reporting)
                                $commandsToExecute | ForEach-Object { $_.ExecutedInParallel = $true; $_.RuntimeIndex = $iter }

                                $progressParams = @{ Activity = "Parallel Processing List: '$listName' (Iter $iter)"; Status = "Executing $($commandsToExecute.Count) commands..."; Id = 1; PercentComplete = -1 }
                                Write-Progress @progressParams

                                # Use $using:executionModulePath defined earlier
                                $collectedResults = $commandsToExecute | ForEach-Object -Parallel {
                                    # --- Inside the Parallel Thread ---
                                    $threadContext = $using:parallelContext
                                    $parentAction = $using:action # Get the action type (list or command)
                                    $defaultCsvPath = $using:Global:PowerPath_DefaultCommandFile # Get default path
                                    $cmdInfo = $_
                                    $modPath = $using:executionModulePath # Get module path from outer scope

                                    try { Import-Module -Name $modPath -Force -Scope Global -ErrorAction Stop }
                                    catch { Write-Warning "Failed to import PP.Execution module in parallel thread (Path: $modPath). Error: $($_.Exception.Message)" }

                                    if ($threadContext.GlobalVariableAccess -and $null -ne $threadContext.GlobalVars) {
                                        $threadContext.GlobalVars | ForEach-Object { try { Set-Variable -Name $_.Name -Value $_.Value -Scope Global -Force -ErrorAction Stop } catch { Write-Warning "Failed to inject variable '$($_.Name)'. Error: $($_.Exception.Message)" } }
                                    }

                                    $shouldRun = $true # Default assumption
                                    $conditionEvaluationError = $null
                                    $conditionString = $null
                                    $evaluatedViaPattern = $false # Flag

                                    # --- Step 1: Get the Condition String Source ---
                                    if ($parentAction.Type -eq 'list') {
                                        if ($cmdInfo.PSObject.Properties.Name -contains 'Condition') {
                                            $conditionString = $cmdInfo.Condition
                                            # Write-Host "PARALLEL-DEBUG: Found Condition property from list item '$($cmdInfo.CustomName)'."
                                        } else {
                                            # Write-Host "PARALLEL-DEBUG: No Condition property found for list item '$($cmdInfo.CustomName)'."
                                            $conditionString = $null
                                        }
                                    } elseif ($parentAction.Type -eq 'command') {
                                        # Write-Host "PARALLEL-DEBUG: Action type is 'command' for '$($cmdInfo.CustomName)', looking up condition in default CSV..."
                                        if (Test-Path -LiteralPath $defaultCsvPath -PathType Leaf) {
                                            try {
                                                $defaultCommands = Import-Csv -LiteralPath $defaultCsvPath -ErrorAction SilentlyContinue
                                                if ($null -ne $defaultCommands) {
                                                    $csvEntry = $defaultCommands | Where-Object { $_.CustomName -ceq $cmdInfo.CustomName }
                                                    if ($null -ne $csvEntry -and $csvEntry.PSObject.Properties.Name -contains 'Condition') {
                                                        $conditionString = $csvEntry.Condition
                                                        # Write-Host "PARALLEL-DEBUG: Found condition in default CSV for '$($cmdInfo.CustomName)'."
                                                    } # else { Write-Host "PARALLEL-DEBUG: No matching entry/condition in default CSV for '$($cmdInfo.CustomName)'." }
                                                }
                                            } catch {
                                                Write-Warning "PARALLEL-WARN: Error reading default CSV '$defaultCsvPath' for '$($cmdInfo.CustomName)': $($_.Exception.Message)"
                                            }
                                        } # else { Write-Host "PARALLEL-DEBUG: Default command CSV not found at '$defaultCsvPath'." }
                                    } # End getting condition string source

                                    # --- Step 2: Evaluate the obtained Condition String (if any) ---
                                    if (-not [string]::IsNullOrWhiteSpace($conditionString)) {
                                        # First, check for {$VarName} pattern
                                        if ($conditionString -match '^{\s*\$([a-zA-Z_][a-zA-Z0-9_]*)\s*}$') {
                                            $variableName = $Matches[1]
                                            # Write-Host "PARALLEL-DEBUG: Condition matches variable pattern for `$${variableName}."
                                            # IMPORTANT: Access GVA-injected variables directly, no need for Get-Variable -Scope Global here
                                            #            Assumes GVA injection happened before this point.
                                            if (Test-Path "variable:\Global:$variableName") { # Check if global var exists in this runspace
                                                $variableValue = (Get-Variable -Name $variableName -Scope Global -ValueOnly -ErrorAction SilentlyContinue)
                                                $variableObject = (Get-Variable -Name $variableName -Scope Global -ErrorAction SilentlyContinue) # Get object for Description check

                                                if ($null -ne $variableObject -and $variableObject.Description -eq 'PowerPathCommandVar' -and $variableValue -is [ScriptBlock]) {
                                                    # Execute the PP Variable
                                                    # Write-Host "PARALLEL-DEBUG: Variable `$${variableName}` is a PPVar. Executing..."
                                                    try {
                                                        # Note: Make sure $variableValue actually holds the ScriptBlock
                                                        $result = & $variableValue
                                                        $shouldRun = [bool]$result
                                                        $evaluatedViaPattern = $true
                                                        # Write-Host "PARALLEL-DEBUG: PP Variable execution result: $result -> shouldRun: $shouldRun"
                                                    } catch {
                                                        $errorMessage = "PARALLEL-WARN: Error executing PPVar `$${variableName} as condition: $($_.Exception.Message)"
                                                        Write-Warning $errorMessage
                                                        $shouldRun = $false; $conditionEvaluationError = $errorMessage; $evaluatedViaPattern = $true
                                                    }
                                                } else {
                                                    # Write-Host "PARALLEL-DEBUG: Variable `$${variableName}` not found/not PPVar/not ScriptBlock. Evaluating '$conditionString' as standard PS."
                                                    # Fall through
                                                }
                                            } else {
                                                 # Write-Host "PARALLEL-DEBUG: Global Variable `$${variableName}` not found. Evaluating '$conditionString' as standard PS."
                                                 # Fall through
                                            }
                                        } # End {$VarName} check

                                        # If not handled by pattern, evaluate as standard PowerShell
                                        if (-not $evaluatedViaPattern) {
                                            # Write-Host "PARALLEL-DEBUG: Evaluating condition as standard PS: $conditionString"
                                            try {
                                                $condBlock = [ScriptBlock]::Create($conditionString)
                                                $result = $condBlock.InvokeReturnAsIs()
                                                $shouldRun = [bool]$result
                                                # Write-Host "PARALLEL-DEBUG: Standard PS condition result: $result -> shouldRun: $shouldRun"
                                            } catch {
                                                $errorMessage = "PARALLEL-WARN: Error evaluating standard PS condition '$conditionString': $($_.Exception.Message)"
                                                Write-Warning $errorMessage
                                                $shouldRun = $false; $conditionEvaluationError = $errorMessage
                                            }
                                        }
                                    } else {
                                        # Condition string was empty/null from source, default to run
                                        $shouldRun = $true
                                        # Write-Host "PARALLEL-DEBUG: No condition string found or string was empty, defaulting to run."
                                    } # End condition evaluation

                                    # --- Skip Handling (uses $shouldRun determined above) ---
                                    if (-not $shouldRun) {
                                        # Create the skipped result object (using Add-Member fix)
                                        $skippedResult = $cmdInfo | Select-Object *
                                        $skippedResult | Add-Member -MemberType NoteProperty -Name Status       -Value 'SkippedCondition' -Force
                                        $skippedResult | Add-Member -MemberType NoteProperty -Name StartTime    -Value $null -Force
                                        $skippedResult | Add-Member -MemberType NoteProperty -Name EndTime      -Value $null -Force
                                        $skippedResult | Add-Member -MemberType NoteProperty -Name Duration     -Value ([TimeSpan]::Zero) -Force
                                        $skippedResult | Add-Member -MemberType NoteProperty -Name Output       -Value $null -Force
                                        $skippedResult | Add-Member -MemberType NoteProperty -Name ErrorRecord  -Value $conditionEvaluationError -Force # Store error if any
                                        $skippedResult | Add-Member -MemberType NoteProperty -Name ConditionString    -Value $conditionString -Force
                                        $skippedResult | Add-Member -MemberType NoteProperty -Name ConditionResult    -Value $false           -Force
                                        $skippedResult | Add-Member -MemberType NoteProperty -Name ConditionEvalError -Value $conditionEvaluationError -Force
                                        return $skippedResult # Exit this thread's execution
                                    }
                                    # --- <<< END CORRECTED Parallel Condition Evaluation Logic <<< ---


                                    # Check for break signal BEFORE executing
                                    if ($threadContext.Sync.Break -and $threadContext.BreakOnError) {
                                        $skippedResult = $cmdInfo | Select-Object *
                                        $skippedResult | Add-Member -MemberType NoteProperty -Name Status       -Value 'Skipped' -Force # Set status
                                        $skippedResult | Add-Member -MemberType NoteProperty -Name StartTime    -Value $null -Force
                                        $skippedResult | Add-Member -MemberType NoteProperty -Name EndTime      -Value $null -Force
                                        $skippedResult | Add-Member -MemberType NoteProperty -Name Duration     -Value ([TimeSpan]::Zero) -Force
                                        $skippedResult | Add-Member -MemberType NoteProperty -Name Output       -Value $null -Force
                                        $skippedResult | Add-Member -MemberType NoteProperty -Name ErrorRecord  -Value 'Skipped due to BreakOnError' -Force
                                        return $skippedResult
                                    }

                                    # Execute the command
                                    # Capture output is generally true for parallel to get results back
                                    $singleResult = Invoke-CommandTracked -CommandInfo $cmdInfo -CaptureOutput $true -Strict:$threadContext.Strict

                                    # Signal break AFTER failure, if applicable
                                    if ($singleResult.Status -eq 'Failure' -and $threadContext.BreakOnError) {
                                        $threadContext.Sync.Break = $true # Signal others to stop
                                    }

                                    return $singleResult
                                    # --- End of Parallel Thread ---
                                } -ThrottleLimit 10 # Use throttle limit

                                Write-Progress @progressParams -Completed

                                # Post-Parallel Processing
                                $listSuccessCount = 0; $listFailCount = 0; $listSkipBreakCount = 0; $listSkipConditionCount = 0
                                if ($null -ne $collectedResults) {
                                    foreach ($item in $collectedResults) {
                                        if ($null -ne $item) {
                                            # Add results to the main list used for reporting
                                            $currentListResults.Add($item)
                                            # Increment counters based on the actual status returned from the thread
                                            switch ($item.Status) {
                                                'Success'          { $listSuccessCount++; break }
                                                'Failure'          { $listFailCount++; break }
                                                'Skipped'          { $listSkipBreakCount++; break } # Assumes 'Skipped' is only from BreakOnError signal
                                                'SkippedCondition' { $listSkipConditionCount++; break } # Count new skip status
                                                default            { Write-Warning "PARALLEL-POST: Encountered unexpected status '$($item.Status)' for command '$($item.CustomName)'" }
                                            }
                                        } else { Write-Warning "PARALLEL-POST: Received a null result object from a parallel thread." }
                                    }
                                } else { Write-Warning "PARALLEL-POST: Collected results variable was null after parallel execution." }
                                if ($sync.Break) { $script:StopPPRun = $true }

                            } # End if/else parallel
                            if ($script:StopPPRun) { break } # Exit outer for iteration loop if break triggered
                        } # End for iteration loop
                    } catch { # Catch errors during execution phase
                         Write-Error "Unexpected error during command execution for '$($action.Input)': $($_.Exception.Message)"
                         $remainingCmds = $commandsToExecute.Count - $listSuccessCount - $listFailCount - $listSkipBreakCount - $listSkipConditionCount
                        if ($remainingCmds -gt 0) { $listFailCount += $remainingCmds } # Assume remaining ones failed
                        if ($BreakOnError) { $script:StopPPRun = $true }
                    } finally { $stopwatchAction.Stop() }
                    # === Calculate FINAL counts AFTER iteration loop ===
                    $finalSuccessCount = ($currentListResults | Where-Object Status -eq 'Success').Count
                    $finalFailCount = ($currentListResults | Where-Object Status -eq 'Failure').Count
                    $finalSkipConditionCount = ($currentListResults | Where-Object Status -eq 'SkippedCondition').Count
                    $finalSkipBreakCount = ($currentListResults | Where-Object Status -eq 'Skipped').Count
                    # ====================================================

                    # --- Summary for this Action ---
                   # --- Consolidated Processing Footer (with counts) ---
                if (-not $isSingleCommandRun) { # Added conditional check from previous step
                    $skippedParts = [System.Collections.Generic.List[string]]::new()
                    # Use FINAL counts here
                    if ($finalSkipConditionCount -gt 0) { $skippedParts.Add("$finalSkipConditionCount Condition") }
                    if ($finalSkipBreakCount -gt 0) { $skippedParts.Add("$finalSkipBreakCount BreakOnError") }
                    $skippedSummary = if ($skippedParts.Count -gt 0) { ", $($skippedParts -join '/') Skipped" } else { "" }
                    # Use FINAL counts and total results count
                    $totalExecutedOrSkipped = $currentListResults.Count # Total items processed across iterations
                    # You might want $listTotalPotentialCommands * $iterationCount for the 'defined' part if relevant
                    Write-Host "Processing complete for command list [$($action.Input)] in $($stopwatchAction.Elapsed.TotalSeconds.ToString('F3'))s ! `n($finalSuccessCount Succeeded, $finalFailCount Failed$skippedSummary / $totalExecutedOrSkipped processed)`n" -ForegroundColor White # Or Cyan
                # --- End Consolidated Footer ---

                    # Store results for the final report
                    if (-not [string]::IsNullOrWhiteSpace($listName)) {
                        if ($allResultsByList.ContainsKey($listName)) { $allResultsByList[$listName].AddRange($currentListResults) }
                        else { $allResultsByList[$listName] = $currentListResults }
                    } else { Write-Warning "Could not store results - listName was empty for input '$($action.Input)'." }
                }
                } else { # ($commandsToExecute.Count -eq 0)
                     Write-Warning "No valid commands found to execute for '$($action.Input)'. Check CSV content (especially 'CommandScript' column) or variable definition."
                     if (-not [string]::IsNullOrWhiteSpace($listName)) { if (-not $allResultsByList.ContainsKey($listName)) { $allResultsByList[$listName] = [System.Collections.Generic.List[PSCustomObject]]::new() } }
                }
                # --- End Execute Prepared Commands ---
            
            } # --- End Main Action Execution Loop ---

        } # End Outer Try for execution
        finally {
            # --- Cleanup Env Var ---
            Write-Debug "Clearing PP_IS_NESTED_RUN."
            Remove-Item Env:\PP_IS_NESTED_RUN -ErrorAction SilentlyContinue
            # --- End Cleanup ---
        }

        # --- Final Report Generation ---
    if (-not $isSingleCommandRun) {
        # Write-Host "`n--- Command Status Report ---" -ForegroundColor Cyan
        if ($allResultsByList.Count -gt 0) {
            foreach ($reportListName in $allResultsByList.Keys | Sort-Object) {
                 $listResults = $allResultsByList[$reportListName]
                 if ($null -eq $listResults) { Write-Host " (Internal state error: Result list is null for '$reportListName')"; continue }
                 $groupedResults = $listResults | Group-Object -Property RuntimeIndex | Sort-Object -Property @{Expression={$_.Name -as [int]}}
                 foreach ($iterGroup in $groupedResults) {
                    #  $currentIter = $iterGroup.Name
                    #  $headerSuffix = if ($iterationCount -gt 1) { " [Iteration $currentIter/$iterationCount]" } else { "" }
                    #  $header = "List/Command: [$reportListName]$headerSuffix"
                    #  Write-Host $header -ForegroundColor Blue
                     $resultsForThisIteration = $iterGroup.Group | Sort-Object OriginalIndex
                     if ($resultsForThisIteration.Count -eq 0) { Write-Host " (No results recorded for this list/iteration)"; continue }
                     foreach ($result in $resultsForThisIteration) {
                        # Reset flag for each result
                        $script:printConditionManually = $false
                        # --- Prepare placeholder for condition details ---
                        $conditionOutputInfo = $null # Will store hashtable if condition exists
                    
                        # --- 1. Determine Base Info (Same as before) ---
                        $statusIndicator = switch ($result.Status) {
                            'Success'          { "🟢" }
                            'Failure'          { "🔴" }
                            'Skipped'          { "⚪" } # For BreakOnError
                            'SkippedCondition' { "⚪" } # For Condition skips
                            default            { "❓" }
                        }
                        # Show duration only if executed (Success or Failure)
                        $durationString = if ($result.Status -match 'Success|Failure') {
                                           if ($null -ne $result.Duration) { " ($($result.Duration.TotalSeconds.ToString('N3'))s)" } else { "" }
                                       } else { "" }
                        $outputLine = "$statusIndicator#$($result.OriginalIndex)$durationString > $($result.CommandString)"
                    
                        # --- 2. Check for Condition Info and Prepare Details ---
                        if ($result.PSObject.Properties.Name -contains 'ConditionString' -and -not [string]::IsNullOrWhiteSpace($result.ConditionString)) {
                            $script:printConditionManually = $true # Signal manual print
                    
                            $condStr = $result.ConditionString
                            $condResult = if ($result.PSObject.Properties.Name -contains 'ConditionResult') { $result.ConditionResult } else { $null }
                            $condEvalError = if ($result.PSObject.Properties.Name -contains 'ConditionEvalError') { $result.ConditionEvalError } else { $null }
                    
                            # Determine Status Text & Color
                            $conditionStatusText = ""
                            $conditionColor = "Gray"
                            $reason = $null
                    
                            if ($null -ne $condEvalError) {
                                $conditionStatusText = "C=ERR"
                                $conditionColor = "Yellow"
                                $reason = $condEvalError -replace '^PARALLEL-WARN:\s*' -replace 'Condition evaluation FAILED.*?Error:\s*'
                            } elseif ($null -ne $condResult) {
                                $conditionStatusText = if ($condResult) { "C=T" } else { "C=F" }
                                $conditionColor = if ($condResult) { "Gray" } else { "DarkGray" }
                            } else {
                                $conditionStatusText = "C=?" # Fallback
                            }
                    
                            # Store details needed for printing
                            $conditionOutputInfo = @{
                                StatusText = $conditionStatusText
                                Color = $conditionColor
                                Script = $condStr
                                Reason = $reason
                            }
                        }
                    
                        # --- 3. Append OTHER details ONLY IF Manual Print is NOT needed ---
                        if (-not $script:printConditionManually) {
                            # Keep your existing logic for appending Error/Skipped details here
                            if ($result.Status -eq 'Failure' -and $null -ne $result.ErrorRecord) {
                               # --- Original Failure Handling ---
                                $isCommandNotFound = $false
                                # ... (CommandNotFoundException check) ...
                                if ($isCommandNotFound -and $result.ExecutedInParallel) {
                                     $outputLine += " - Error: Command not found..." # Abbreviated
                                } else {
                                     $errorMsg = try { ($result.ErrorRecord.Exception.Message).Trim() } catch { $result.ErrorRecord.ToString() }
                                     $outputLine += " - Error: $errorMsg"
                                }
                                # --- End Original Failure Handling ---
                            } elseif ($result.Status -eq 'Skipped') {
                                $outputLine += " - Skipped (BreakOnError)"
                            }
                            # IMPORTANT: No need for the SkippedCondition elseif here anymore,
                            # because it's handled by $script:printConditionManually being true.
                        }
                         # --- 4. Printing ---
                         if ($script:printConditionManually) {
                            # Print base line (Icon, Index, Duration, Cmd)
                            Write-Host $outputLine -NoNewline
                            # Print condition part: " | C=X [ script ]"
                            Write-Host " | " -NoNewline
                            Write-Host $conditionOutputInfo.StatusText -ForegroundColor $conditionOutputInfo.Color -NoNewline
                            # Print condition script itself in brackets, default color (or choose Gray)
                            Write-Host " [ $($conditionOutputInfo.Script) ]" -NoNewline
                            # Append reason if eval failed
                            if ($null -ne $conditionOutputInfo.Reason) {
                                Write-Host " (Error: $($conditionOutputInfo.Reason))" -ForegroundColor Yellow -NoNewline
                            }
                            # Terminate line
                            Write-Host ""
                        } else {
                            # Default behavior: Print the fully constructed $outputLine for results without conditions
                            Write-Host $outputLine
                        }
                    } # End foreach ($result in $resultsForThisIteration)
                 } # End foreach iterGroup
             } # End foreach reportListName
        } else { Write-Host " (No command lists/variables were processed or generated reportable results)" }
        # Write-Host "-----------------------------" -ForegroundColor Cyan
    }
        #endregion
    }
    'set' { 
        #region SET COMMAND
        Write-Debug "DEBUG: Set command detected. Set: $($PSCmdlet.ParameterSetName)"
        if ($PSCmdlet.ParameterSetName -eq 'Set') {
            # --- Logic for setting/updating condition ---
            $groupNameForMsg = $null # For messages

            # 1. Determine Target Command CSV File
            $targetCsvPath = $null
            if ($PSBoundParameters.ContainsKey('Group')) {
                $groupNameForMsg = $Group # Keep original casing for message
                $targetCsvPath = Join-Path $Global:PowerPath_CommandDataDir "pp_commands_$($Group.ToLower()).csv"
                Write-Debug "Targeting command group: '$groupNameForMsg' -> File: $targetCsvPath"
            } else {
                $targetCsvPath = $Global:PowerPath_DefaultCommandFile # Use default file path
                Write-Debug "Targeting default command file: $targetCsvPath"
            }

            # 2. Check if CSV exists
            if (-not (Test-Path -LiteralPath $targetCsvPath -PathType Leaf)) {
                $groupMsg = if ($groupNameForMsg) { " group '$groupNameForMsg'" } else { " default commands" }
                Write-Error "Cannot set condition: Command file for$groupMsg not found at '$targetCsvPath'."
                break # Exit the 'set' case
            }

            # Phase 5 guard parity (Command WS3): refuse to modify a damaged
            # command file, exactly as the path side does - before the import
            # below can misread it and before any write or success message.
            if (-not (Assert-PowerPathFileWritable -FilePath $targetCsvPath -Kind 'Commands')) { break }

            # 3. Import the CSV data
            $commands = $null
            try {
                # Use -LiteralPath to handle potential special characters
                $commands = Import-Csv -LiteralPath $targetCsvPath -ErrorAction Stop
                Write-Debug "Imported $($commands.Count) commands from $targetCsvPath"
            } catch {
                Write-Error "Failed to import commands from '$targetCsvPath'. Error: $($_.Exception.Message)"
                break # Exit the 'set' case
            }

            # Handle potentially empty CSV after import
            if ($null -eq $commands) { $commands = @() } # Ensure it's an empty array, not null

            # 4. Find the command by CustomName (case-sensitive match for reliability)
            #    If you want case-insensitive, use: -eq $Name
            $commandToUpdate = $commands | Where-Object { $_.CustomName -ceq $Name } # Use -ceq for case-sensitive

            # 5. Handle if command not found
            if ($null -eq $commandToUpdate) {
                $groupMsg = if ($groupNameForMsg) { " in group '$groupNameForMsg'" } else { "" }
                Write-Error "Command '$Name' not found$groupMsg."
                break # Exit the 'set' case
            }
            # Note: Assuming no duplicates due to 'add' overwriting. If duplicates were possible, check $commandToUpdate.Count here.

            # 6. Ensure 'Condition' Column exists in the data
            if ($commands.Count -gt 0 -and $commands[0].PSObject.Properties.Name -notcontains 'Condition') {
                Write-Verbose "Adding 'Condition' column to in-memory data before update..."
                foreach ($cmd in $commands) {
                    # Add empty string as default. Null might cause issues with Export-Csv in some PS versions.
                    $cmd | Add-Member -MemberType NoteProperty -Name Condition -Value "" -Force
                }
                Write-Debug "Finished adding 'Condition' property to all loaded command objects."
            } elseif ($commands.Count -eq 0) {
                Write-Debug "CSV file was empty or header-only, proceeding to update found command (this case shouldn't be hit if commandToUpdate was found)."
                # This state is unlikely if commandToUpdate was found, but good to acknowledge.
                # We might need to add the Condition property directly to commandToUpdate if $commands was empty.
                # Let's ensure the property exists on the specific object just in case.
                if ($commandToUpdate.PSObject.Properties.Name -notcontains 'Condition') {
                    $commandToUpdate | Add-Member -MemberType NoteProperty -Name Condition -Value "" -Force
                }
            }


            # 7. Update the Condition property for the target command
            try {
                $commandToUpdate.Condition = $Condition # $Condition from parameter, AllowEmptyString is true
                Write-Debug "Updated condition in memory for '$Name' to '$Condition'"
            } catch {
                Write-Error "Failed to update condition property for '$Name' in memory. Error: $($_.Exception.Message)"
                break
            }


            # 8. Export the modified data back to CSV
            try {
                Write-Debug "Exporting updated command list back to '$targetCsvPath'"
                # Ensure consistent export even if only one command exists
                $exportInput = if ($commands.Count -eq 1 -and $commands[0] -eq $commandToUpdate) {
                                ,$commandToUpdate # Force Export-Csv to treat single object as array
                            } else {
                                $commands
                            }
                # Select only expected columns to avoid extra PSObject properties, ensure Condition is included if added
                $exportColumns = @('Index', 'CommandScript', 'CustomName') # Base columns
                if (($commands.Count -gt 0 -and $commands[0].PSObject.Properties.Name -contains 'Condition') -or `
                    ($commandToUpdate.PSObject.Properties.Name -contains 'Condition')) {
                    $exportColumns += 'Condition'
                }

                # Atomic save (Phase 5 mechanism, Command WS3): export to a temp
                # file in the same directory, then swap into place. The export
                # arguments are unchanged, so the written bytes are unchanged.
                $tempCommandFile = New-PowerPathTempPath -TargetPath $targetCsvPath
                try {
                    $exportInput | Select-Object $exportColumns | Export-Csv -LiteralPath $tempCommandFile -NoTypeInformation -Force -ErrorAction Stop
                    Complete-PowerPathAtomicSwap -TempPath $tempCommandFile -TargetPath $targetCsvPath
                } catch {
                    Remove-Item -LiteralPath $tempCommandFile -Force -ErrorAction SilentlyContinue
                    throw
                }
                $groupMsg = if ($groupNameForMsg) { " in group '$groupNameForMsg'" } else { "" }
                Write-Host "Successfully updated condition for '$Name'$groupMsg." -ForegroundColor Green
            } catch {
                Write-Error "Failed to export updated commands to '$targetCsvPath'. Error: $($_.Exception.Message)"
                break # Exit the 'set' case
            }
            # --- End logic for Set Condition ---
        } else {
            Write-Error "Unsupported parameter combination for the 'set' command."
            # Add more 'elseif ($PSCmdlet.ParameterSetName -eq ...)' here for future 'set' operations
        }
        #endregion
    }
    'help' {
        Show-Help
        exit 0
    }
}
