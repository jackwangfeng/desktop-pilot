"""Predeclared public-page tasks. Only the goal goes to either model."""

FIELD = {
    "epoch": (
        "https://www.epochconverter.com/",
        "Replace the Unix timestamp input with 1700000123 and leave it there without converting.",
        "document.querySelector('#ecinput').value==='1700000123'",
    ),
    "giga": (
        "https://www.gigacalculator.com/calculators/percentage-calculator.php",
        "Choose percent difference between X and Y and enter 42 for X and 65 for Y. Stop before calculating.",
        "document.querySelector('#op6').checked && +document.querySelector('#valx').value===42 && +document.querySelector('#valy').value===65",
    ),
    "words": (
        "https://wordcounter.net/",
        "Enter exactly Pine river valley in the writing area. Leave the counter showing three words.",
        "document.querySelector('#box').value==='Pine river valley' && /3 words/i.test(document.body.innerText)",
    ),
    "todo": (
        "https://todomvc.com/examples/react/dist/",
        "Create a single todo named Water plants by typing it and pressing Enter. Leave it active.",
        "document.querySelectorAll('.todo-list li').length===1 && document.querySelector('.todo-list li label')?.innerText==='Water plants' && !document.querySelector('.todo-list li input[type=checkbox]').checked",
    ),
    "search": (
        "https://www.bing.com/",
        "Enter alpine lakes in the web search field without running the search.",
        "document.querySelector('#sb_form_q').value==='alpine lakes'",
    ),
    "iana": (
        "https://www.iana.org/domains/root/db",
        "Filter the root zone database by typing museum in Search Term. Leave the .museum row visible.",
        "document.querySelector('#txtSearch').value==='museum' && /[.]museum/i.test(document.body.innerText) && !/[.]aaa\\b/i.test(document.body.innerText)",
    ),
    "percent": (
        "https://percentagecalculator.net/",
        "Use the first calculator to calculate 15 percent of 240. Leave the result displayed.",
        "[...document.querySelectorAll('#f1 input[type=text]')].map(e=>Number(e.value)).join(',')==='15,240,36'",
    ),
    "time": (
        "https://www.timecalculator.net/",
        "Set up 5 hours 24 minutes minus 2 hours 13 minutes, both seconds zero. Do not calculate.",
        "['hour','minute','second','hours','minutes','seconds'].map(id=>Number(document.getElementById(id).value)).join(',')==='5,24,0,2,13,0' && document.querySelector('#option-subtract').checked",
    ),
}

# These checks run before timing and never enter a model request.
REQUIRED = {
    "epoch": "#ecinput",
    "giga": "#op6,#valx,#valy",
    "words": "#box",
    "todo": 'input[aria-label="New Todo Input"]',
    "search": "#sb_form_q",
    "iana": "#txtSearch",
    "percent": "#f1 input[readonly]",
    "time": "#hour,#hours,#minute,#minutes,#option-subtract",
}
