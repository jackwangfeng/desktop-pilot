ObjC.import('Foundation');
const input = $.NSFileHandle.fileHandleWithStandardInput;
const output = $.NSFileHandle.fileHandleWithStandardOutput;
const chrome = Application('Google Chrome');
while (input.readDataOfLength(1).length > 0) {
    let tab = chrome.windows[0].activeTab;
    let value = [chrome.frontmost(), tab.id(), tab.url()].join(', ') + '\n';
    output.writeData($(value).dataUsingEncoding($.NSUTF8StringEncoding));
}
