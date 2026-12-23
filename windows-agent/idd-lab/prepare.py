"""Generate the lab-only driver from the pinned Microsoft MS-PL sample."""
from pathlib import Path
import hashlib
import shutil
import sys
import urllib.request

REV = 'bc620750290b6bd463a8168ade5e54255ab9cac7'
BASE = f'https://raw.githubusercontent.com/microsoft/Windows-driver-samples/{REV}/'
DEST = Path(sys.argv[1])
DEST.mkdir(exist_ok=True, parents=True)
HERE = Path(__file__).resolve().parent


def get(name, sha):
    path = 'video/IndirectDisplay/IddSampleDriver/' + name
    raw = urllib.request.urlopen(BASE + path, timeout=40).read()
    if hashlib.sha256(raw).hexdigest() != sha:
        raise RuntimeError(f'unexpected upstream sample: {name}')
    return raw.decode('utf-8-sig')


def replace(s, old, new):
    if s.count(old) != 1:
        raise RuntimeError(f'expected exactly one {old}')
    return s.replace(old, new)


header = get('Driver.h', '1e9a431342cb57e3cc14e9d9f671c4def164eeaaa0b99dc33f00de1e37487c0c')
src = get('Driver.cpp', 'b6e9320291372a3f041e0bea716e15e7bc3d8df6359169e822d3eb3a281bdf3f')
inf = get('IddSampleDriver.inf', 'cbbdb28ff33a515515d63e2c7c3562f77c9d2ab0e44733deb3df92ca38ae9e36')
header = replace(header, '#include "Trace.h"', '')
src = replace(src, '#include "Driver.tmh"', '#include "frame.h"')
src = replace(src, 'IDD_SAMPLE_MONITOR_COUNT = 3', 'IDD_SAMPLE_MONITOR_COUNT = 1')
src = replace(src, 'Status = IddCxDeviceInitConfig(', '''IddConfig.EvtIddCxDeviceIoControl = pilot::Receive;
    Status = IddCxDeviceInitConfig(''')
src = replace(src, 'Status = IddCxDeviceInitialize(Device);', '''Status = IddCxDeviceInitialize(Device);
    if (!NT_SUCCESS(Status)) return Status;
    Status = WdfDeviceCreateDeviceInterface(Device,&pilot::Interface,nullptr);
    if (!NT_SUCCESS(Status)) return Status;''')
src = replace(src, 'void SwapChainProcessor::RunCore()\n{', '''void SwapChainProcessor::RunCore()
{
    pilot::Capture capture;''')
i = src.index('            // TODO: Process the frame here')
j = src.index('            AcquiredBuffer.Reset();', i)
src = src[:i] + '''            capture.submit(m_hSwapChain, Buffer.MetaData, m_Device->Device.Get(),
                           m_Device->DeviceContext.Get());
''' + src[j:]
src = replace(src, 'hr = IddCxSwapChainFinishedProcessingFrame(m_hSwapChain);',
              '''hr = IddCxSwapChainFinishedProcessingFrame(m_hSwapChain);
            if (SUCCEEDED(hr)) capture.publish(m_Device->DeviceContext.Get());''')
inf = inf.replace('IddSampleDriver', 'PilotIddLab').replace('$ARCH$', 'amd64')
inf = inf.replace('$UMDFVERSION$', '2.25.0')
inf = inf.replace('<Your manufacturer name>', 'DesktopPilot Lab')
inf = replace(inf, 'DriverVer= ;', 'DriverVer=01/01/2025,0.1.0.1 ;')
inf = replace(inf, '[MyDevice_HardwareDeviceSettings]', '''[MyDevice_HardwareDeviceSettings]
HKR,,Security,,"D:P(A;;GA;;;SY)(A;;GA;;;BA)"''')
inf = '\n'.join(line for line in inf.splitlines() if 'Install, PilotIddLab ' not in line)
(DEST/'Driver.cpp').write_text(src, encoding='utf-8')
(DEST/'Driver.h').write_text(header, encoding='utf-8')
(DEST/'PilotIddLab.inf').write_bytes((inf+'\n').replace('\n','\r\n').encode('ascii'))
(DEST/'MS-PL.txt').write_bytes(urllib.request.urlopen(BASE+'LICENSE',timeout=40).read())
for name in ['frame.h','build.cmd']:
    shutil.copy(HERE/name,DEST/name)
