# Candidate-only PS 5.1 grammar and literal C# compilation check, never execute the scripts.
$ErrorActionPreference='Stop'
Set-StrictMode -Version Latest
[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
$phase='HOST'
function Mark([string]$label){$script:phase=$label;[Console]::WriteLine('PIXH_UIA_COMPILE_PHASE='+$label)}
trap { [Console]::WriteLine('PIXH_UIA_COMPILE_BLOCKED='+$phase);exit 1 }
if($PSVersionTable.PSEdition -cne 'Desktop' -or $PSVersionTable.PSVersion.Major -ne 5 -or $PSVersionTable.PSVersion.Minor -ne 1){throw 'host'}
$sources=@{}
foreach($item in @(@('COMMON','team_execution_windows_uia_common.ps1'),
                  @('READONLY','team_execution_windows_uia_probe.ps1'),
                  @('DENIAL','team_execution_windows_uia_denial.ps1'))){
 $label=$item[0];Mark ('PARSE_'+$label)
 $tokens=$null;$errors=$null
 $ast=[System.Management.Automation.Language.Parser]::ParseFile((Join-Path $PSScriptRoot $item[1]),[ref]$tokens,[ref]$errors)
 if($errors.Count -ne 0){
  $known=@('UnexpectedToken','MissingEndCurlyBrace','MissingEndParenthesisInExpression','MissingEndParenthesisInMethodCall',
           'TerminatorExpectedAtEndOfString','MissingExpression','InvalidVariableReferenceWithDrive')
  $selected=$errors[0];$code='OTHER'
  if($selected.ErrorId -cin $known){$code=$selected.ErrorId}
  $line=0;$column=0
  if($null -ne $selected.Extent){
   $l=$selected.Extent.StartLineNumber;$c=$selected.Extent.StartColumnNumber
   if($l -ge 1 -and $l -le 10000 -and $c -ge 1 -and $c -le 1000){$line=$l;$column=$c}
  }
  [Console]::WriteLine('PIXH_UIA_COMPILE_PARSE_ERROR='+$label+':'+$code+':L'+$line+':C'+$column);throw 'parse'
 }
 $commands=@($ast.FindAll({param($node) $node -is [System.Management.Automation.Language.CommandAst] -and $node.GetCommandName() -ceq 'Add-Type'},$true))
 $literals=@(foreach($command in $commands){
  $parts=$command.CommandElements
  for($i=0;$i -lt $parts.Count-1;$i++){
   if($parts[$i] -is [System.Management.Automation.Language.CommandParameterAst] -and $parts[$i].ParameterName -ceq 'TypeDefinition'){
    $literal=$parts[$i+1]
    if($literal -isnot [System.Management.Automation.Language.StringConstantExpressionAst] -or
       $literal.Value.Length -lt 1 -or $literal.Value.Length -gt 65536){throw 'literal'}
    $literal.Value
   }
  }
 })
 if($label -ceq 'READONLY'){if($literals.Count -ne 0){throw 'literal'}}
 else {if($literals.Count -ne 1){throw 'literal'};$sources[$label]=$literals[0]}
}
Mark 'ASSEMBLIES'
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes -ErrorAction Stop
$references=@(([System.Windows.Automation.InvokePattern]).Assembly.Location,([System.Windows.Automation.AutomationPattern]).Assembly.Location)
if($references.Count -ne 2 -or $references[0] -ceq $references[1]){
 [Console]::WriteLine('PIXH_UIA_COMPILE_REFERENCE_IDENTITY=REFUSED');throw 'references'
}
# Exactly the same literal source strings and reference pair as actual files.
# Add-Type only compiles/loads declarations. No UI Automation pattern is called.
Mark 'COMPILE_COMMON'
Add-Type -TypeDefinition $sources['COMMON'] -ErrorAction Stop
Mark 'COMPILE_DENIAL'
Add-Type -ReferencedAssemblies $references -TypeDefinition $sources['DENIAL'] -ErrorAction Stop
[Console]::WriteLine('PIXH_UIA_COMPILE_READY')
