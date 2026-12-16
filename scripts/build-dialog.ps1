param(
    [ValidateSet('build', 'running', 'run')]
    [string]$Mode = 'run'
)

# 交互对话框：由 build.bat 调用。
#   -Mode build：选择打包版本，返回码
#       0 = 发布版（无控制台、精简内存）
#       1 = 调试版（控制台黑窗口 + 调试信息）
#       2 = 取消
#   -Mode running：检测到程序正在运行时的询问框，返回码
#       0 = 继续运行（勾选关闭进程，由脚本结束进程）
#       1 = 继续运行（未勾选，保持进程）
#       2 = 停止运行（由脚本结束进程）
#       3 = 取消（关闭窗口）
#   -Mode run：打包复制完成后的询问框，返回码
#       0 = 运行
#       1 = 取消

Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing

$font = New-Object System.Drawing.Font('Microsoft YaHei UI', 9)

$form = New-Object System.Windows.Forms.Form
$form.Text = 'VaM Manager'
$form.Font = $font
$form.StartPosition = 'CenterScreen'
$form.FormBorderStyle = 'FixedDialog'
$form.MaximizeBox = $false
$form.MinimizeBox = $false
$form.TopMost = $true
$form.Width = 420
$form.Height = 210

$script:code = 3

if ($Mode -eq 'build') {
    $script:code = 2
    $form.Width = 560
    $form.Height = 285
    $form.Text = 'VaM Manager 打包'

    $label = New-Object System.Windows.Forms.Label
    $label.Text = "请选择本次打包的版本：`r`n`r`n发布版：隐藏控制台黑窗口，精简内存，不启用诊断日志（推荐）`r`n调试版：显示控制台黑窗口，保留调试信息与诊断日志"
    $label.SetBounds(20, 18, 510, 78)
    $form.Controls.Add($label)

    $btnRelease = New-Object System.Windows.Forms.Button
    $btnRelease.Text = '发布版'
    $btnRelease.SetBounds(120, 195, 100, 34)
    $btnRelease.Add_Click({
        $script:code = 0
        $form.Close()
    })
    $form.Controls.Add($btnRelease)
    $form.AcceptButton = $btnRelease

    $btnDebug = New-Object System.Windows.Forms.Button
    $btnDebug.Text = '调试版'
    $btnDebug.SetBounds(230, 195, 100, 34)
    $btnDebug.Add_Click({
        $script:code = 1
        $form.Close()
    })
    $form.Controls.Add($btnDebug)

    $btnCancel = New-Object System.Windows.Forms.Button
    $btnCancel.Text = '取消'
    $btnCancel.SetBounds(340, 195, 100, 34)
    $btnCancel.Add_Click({
        $script:code = 2
        $form.Close()
    })
    $form.Controls.Add($btnCancel)
}
elseif ($Mode -eq 'running') {
    $label = New-Object System.Windows.Forms.Label
    $label.Text = "VaM Manager 当前正在运行。`r`n继续打包前请确认是否关闭当前进程。"
    $label.SetBounds(20, 18, 375, 46)
    $form.Controls.Add($label)

    $check = New-Object System.Windows.Forms.CheckBox
    $check.Text = '关闭当前进程'
    $check.Checked = $true
    $check.SetBounds(22, 70, 200, 24)
    $form.Controls.Add($check)

    $btnContinue = New-Object System.Windows.Forms.Button
    $btnContinue.Text = '继续运行'
    $btnContinue.SetBounds(175, 122, 100, 32)
    $btnContinue.Add_Click({
        if ($check.Checked) { $script:code = 0 } else { $script:code = 1 }
        $form.Close()
    })
    $form.Controls.Add($btnContinue)
    $form.AcceptButton = $btnContinue

    $btnStop = New-Object System.Windows.Forms.Button
    $btnStop.Text = '停止运行'
    $btnStop.SetBounds(285, 122, 100, 32)
    $btnStop.Add_Click({
        $script:code = 2
        $form.Close()
    })
    $form.Controls.Add($btnStop)
}
else {
    $label = New-Object System.Windows.Forms.Label
    $label.Text = '打包与复制已完成，是否立即运行新版本？'
    $label.SetBounds(20, 30, 375, 40)
    $form.Controls.Add($label)

    $btnRun = New-Object System.Windows.Forms.Button
    $btnRun.Text = '运行'
    $btnRun.SetBounds(190, 112, 90, 32)
    $btnRun.Add_Click({
        $script:code = 0
        $form.Close()
    })
    $form.Controls.Add($btnRun)
    $form.AcceptButton = $btnRun

    $btnCancel = New-Object System.Windows.Forms.Button
    $btnCancel.Text = '取消'
    $btnCancel.SetBounds(295, 112, 90, 32)
    $btnCancel.Add_Click({
        $script:code = 1
        $form.Close()
    })
    $form.Controls.Add($btnCancel)
}

$form.ShowDialog() | Out-Null
$form.Dispose()
exit $script:code
