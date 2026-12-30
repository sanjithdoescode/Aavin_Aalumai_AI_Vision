import { part, steps, table, pic, note, flow, lines, checks, stack, pair, see } from './book.mjs'
export const pages = []
let group
const add = (num, short, title, lead, ...items) =>
  pages.push({ num, short, title, lead, group, body: items.join('') })

group = 'Start the shift'
add(
  3,
  'First shift checklist',
  'Your first five minutes',
  'The overhead camera follows each crate, counts the milk pouches it can see and checks the result against a 12 litre target.',
  flow(['Watch', 'Camera view'], ['Read', 'Crate result'], ['Confirm', 'Saved record']),
  steps(
    [
      'Open the operator dashboard',
      'Use the plant bookmark on the control computer. Unlock the controls with the token issued to you. ' +
        see(4, 'Sign in'),
    ],
    [
      'Check the picture',
      'Match the belt, crate position and movement on screen to your line. Check for <b>Live data</b>. Stop here if you see Replay or Simulation.',
    ],
    [
      'Check how crates will be recorded',
      'On <b>Live Operations</b>, check <b>Auto-log ON</b> and the counting mode agreed for this run. Ask the shift lead about any change.',
    ],
    [
      'Watch a complete inspection',
      'Follow a crate through the centre of the picture. Read the result. With automatic logging on, wait for the crate to leave the inspection area.',
    ],
    [
      'Confirm the record',
      'Open <b>Audit Log</b> and select <b>Recent crate inspections</b>. Match the time, product and result. Confirm that this crate appears once.',
    ],
  ),
  note(
    'If the picture moves but the record is missing',
    'Tell the shift lead. If the screen says <b>Persistence degraded</b>, follow the plant stop procedure immediately. ' +
      see(19, 'When logging stops'),
    'danger',
  ),
)

add(
  4,
  'Sign in and lock',
  'Open the dashboard',
  'Use the address supplied for your line. The operator dashboard has a menu down the left side.',
  part(
    'Where to open it',
    'If the system runs on this computer, the usual address is <b>http://localhost:5000</b>. On other screens use the plant address. If your site starts it by hand, open <b>Aavin Vision AI Dashboard</b> once.',
  ),
  pair(
    pic(1, [489, 333, 462, 274], 'Operator Sign-In. Keep this field private.'),
    stack(
      part(
        '1   Select Unlock',
        'Look in the top right corner or the blue message bar. The sign-in box may open on its own.',
      ),
      part('2   Enter your token', 'Paste it into <b>Operator Token</b>. Select <b>Unlock</b> in the box.'),
    ),
    'middle',
  ),
  pic(
    2,
    [1050, 0, 384, 65],
    'Lock means the controls are available. Live data shows that updates are arriving.',
    72,
  ),
  pair(
    part(
      'If sign-in fails',
      'Check the address and your token with the shift lead. If asked to wait, let the displayed time pass before trying again.',
    ),
    part(
      'When you step away',
      'Select <b>Lock</b>. Look for <b>Unlock</b> or a locked message. If logout fails, stay at the computer and call for help.',
    ),
  ),
  note(
    'One system per line',
    'If the browser cannot connect, tell support. Avoid opening a second copy of the dashboard service.',
  ),
)

add(
  5,
  'Live Operations',
  'Read the live screen',
  'Start with the camera on the left. Read the result on the right. Use the menu to move between screens.',
  pic(2, [0, 0, 1440, 666], 'Live Operations. This example shows an adjusted pass for Delite 500 ml.', 100, [
    [521, 116],
    [1178, 123],
    [639, 556],
    [1205, 626],
  ]),
  table(
    ['Area', 'What to look for'],
    [
      [
        '<i>A</i> Camera',
        'The boxes follow the crate and its pouches. <b>Belt moving</b> or <b>Belt stopped</b> describes what the camera sees.',
      ],
      [
        '<i>B</i> Result',
        'Read the verdict, milk variety, pouch count and litres. A dash means a value is unavailable.',
      ],
      [
        '<i>C</i> Controls',
        'Check the counting mode, automatic logging and the <b>Inspect crate</b> button. ' +
          see(8, 'Manual inspection'),
      ],
      [
        '<i>D</i> Reset',
        'Only reset at handover. Scroll down for shift totals, pass rate and value. ' +
          see(15, 'Reset the counters'),
      ],
    ],
    [29, 71],
  ),
  note(
    'The belt label is an indicator',
    'Use the plant controls and local procedure to stop the conveyor. The dashboard controls the inspection system.',
    'warn',
  ),
)

group = 'Inspect a crate'
add(
  6,
  '12 litre packing targets',
  'Check the packing target',
  'Read the milk name and the size on the pouch. Two packs can look alike and have different targets.',
  table(
    ['Milk variety', 'Size per pouch', 'Pouches', 'Full crate'],
    [
      ['Aavin TeaMate', '1,000 ml', '12', '12 L'],
      ['Aavin TeaMate', '500 ml', '24', '12 L'],
      ['Aavin Delite', '500 ml', '24', '12 L'],
      ['Aavin Gold', '500 ml', '24', '12 L'],
      ['Aavin Delite', '200 ml', '60', '12 L'],
    ],
    [36, 26, 20, 18],
  ),
  pic(
    2,
    [974, 145, 442, 230],
    'Here the camera saw 23 pouches and the system used 24. Read the note under the milk name.',
    60,
  ),
  pair(
    part(
      'Read the two numbers',
      'In <b>24 / 24</b>, the first number is the count used for the result. The second is the target. Litres come from the count and pack size.',
    ),
    part(
      'Check stacked pouches',
      'For Delite 200 ml the system can assume 60 from a visible top layer. The camera cannot confirm how many pouches lie underneath.',
    ),
  ),
  note(
    'A green result can use an estimate',
    'Follow the plant check for hidden layers and any doubtful count, even in Pure Vision.',
    'warn',
  ),
)

add(
  7,
  'Counting modes',
  'Understand an adjusted pass',
  'The camera looks at several views of the same crate. The number it settles on can differ from a single picture.',
  pic(2, [278, 525, 350, 65], 'The highlighted choice here is ±1 Precision.', 64),
  part(
    'Pure Vision',
    'The system uses the count it settles on without the one-pouch adjustment. <b>Strict Pure Vision</b> means the site has locked that adjustment off. The 200 ml layer rule still applies.',
  ),
  part(
    '±1 Precision',
    'For a crate judged to contain one variety, the system can adjust a count one above or below the target. Look for the smaller optical count and the note explaining the change.',
  ),
  table(
    ['500 ml example', 'Pure Vision', '±1 Precision'],
    [
      ['21 seen', '21 / 24 · Underfilled', '21 / 24 · Underfilled'],
      ['23 seen', '23 / 24 · Underfilled', '24 / 24 · Can pass'],
      ['24 seen', '24 / 24 · Pass', '24 / 24 · Pass'],
      ['25 seen', '25 / 24 · Overfilled', '24 / 24 · Can pass'],
    ],
    [31, 36, 33],
  ),
  note(
    'Changing the mode affects the line',
    'Only change it with approval. Select the required button under the camera and check the new label on the result. The change is sent immediately.',
    'warn',
  ),
  part(
    'What does Pass Locked mean?',
    'The system has kept a stable passing result for this crate. Check the Audit Log to confirm it was saved.',
  ),
)

add(
  8,
  'Manual inspection',
  'Record a crate by hand',
  'With Auto-log ON, the system normally saves each qualifying crate as it leaves the inspection area. You do not need to press a button for every crate.',
  pic(2, [276, 338, 674, 252], 'Find Inspect crate below the right edge of the camera picture.'),
  steps(
    [
      'Check the current crate',
      'Use manual inspection only when the shift lead calls for it. Match the crate on your line to the one in the centre of the picture. Wait for a steady result.',
    ],
    [
      'Press Inspect crate once',
      'Wait for <b>Inspecting…</b> to finish. Look for the message giving the crate ID. <b>Already logged</b> means a record exists for this crate.',
    ],
    [
      'Confirm the result',
      'Look in <b>Audit Log</b> under <b>Recent crate inspections</b>. Match the ID or time. If no message appeared, check here before trying anything else.',
    ],
  ),
  note(
    'If the button is grey',
    'The crate may still be entering, already recorded, or outside the inspection area. Also check for a paused camera, a logging warning or a read-only test source.',
  ),
  part(
    'If Auto-log OFF appears',
    'Crates will not be saved automatically. Check with the shift lead before continuing. ' +
      see(16, 'Inspection settings'),
  ),
)

add(
  9,
  'Verdicts and alerts',
  'Act on the result',
  'Read the words as well as the colour. Use the plant’s quality procedure for any crate that needs a second check.',
  table(
    ['Message', 'How to respond'],
    [
      ['Awaiting crate', 'No active result. If a crate is in view, wait for it to reach the centre.'],
      ['SCANNING ENTRY', 'The count is still changing. Wait for the result.'],
      [
        'PASSED',
        'The system accepted the count and variety. Check any adjustment note if the load looks wrong.',
      ],
      [
        'UNDERFILLED',
        'The count is low. For example, 21 / 24 means three short. Flag the crate for a physical count.',
      ],
      ['OVERFILLED', 'The count is high. Check the pouch size and ask for a recount.'],
      [
        'MIXED CRATE',
        'More than one variety appears in the result. Ask the quality team to verify the pack types.',
      ],
      [
        'EMPTY CRATE DETECTED',
        'No pouches were counted. If the crate was full, report the time and check the camera view.',
      ],
    ],
    [36, 64],
  ),
  pair(
    pic(5, [1075, 754, 346, 187], 'ID ending T871 at 21:39:36.'),
    part(
      'Follow up an alert',
      'Open <b>Recent alerts</b>. Note the time and full crate ID. Use <b>View audit log</b> to find the record. ' +
        see(13, 'Find a photo'),
    ),
    'middle',
  ),
  note(
    'Keep the crate identifiable',
    'Follow local procedures to hold a suspect crate for review. A later green result can belong to the next crate.',
    'warn',
  ),
)

group = 'Monitor the shift'
add(
  10,
  'Overhead kiosk',
  'Use the overhead display',
  'The kiosk puts the verdict, count and shift totals in large type for people watching the line.',
  pic(9, null, 'The TV view between crates. Awaiting crate is normal when the centre is clear.', 81),
  steps(
    [
      'Open Overhead kiosk',
      'Use the top-right dashboard button, or open the plant address ending in <b>/monitor</b> on the display.',
    ],
    [
      'Unlock if asked',
      'Enter the operator token privately and select <b>Unlock Kiosk</b>. If available, choose <b>Fullscreen</b>. Use <b>Exit fullscreen</b> to return.',
    ],
    [
      'Confirm the feed',
      'Watch for fresh movement and the next result. If the display reconnects or reloads, recheck the picture. Use the operator dashboard for changes and reports.',
    ],
  ),
  note(
    'If the screen freezes',
    'Check Live Operations on the control computer. If the picture or count is also stuck there, follow ' +
      see(19, 'When logging stops') +
      '.',
    'warn',
  ),
)

add(
  11,
  'Quality and analytics',
  'Check how the shift is going',
  'Use Quality to spot a recurring problem. Use Analytics to see how fast the line has worked since the counters were reset.',
  pic(
    3,
    [267, 88, 1157, 179],
    'Quality & 12 L Compliance. Scroll for all five products and the recent warnings.',
  ),
  pair(
    part(
      'Shift compliance',
      '<b>Passed</b> and <b>Defects</b> cover the current counters. The defect total includes warnings. Pass rate is the percentage of inspections that passed.',
    ),
    part(
      'Recent issues',
      'The product cards show recent issues from a short list of inspections. Check the Audit Log for the individual crates and the full period.',
    ),
  ),
  pic(
    7,
    [270, 283, 1154, 322],
    'Shift Analytics. The left side shows hourly averages. The bars show shares of all pouches.',
  ),
  part(
    'How to read the averages',
    'Check <b>Shift started</b> above the totals. A run of 200 crates in two hours averages 100 crates per hour, including idle time. The shift valuation uses the configured pouch prices.',
  ),
  note(
    'Last reported shift summary',
    'These figures may be old. Check for <b>Live data</b> before using them in a handover.',
    'warn',
  ),
)

group = 'Find and save records'
add(
  12,
  'Shift folders',
  'Find the right shift',
  'Open Audit Log. Use Back or the path above the folders to choose the month, week, day and shift.',
  pic(
    4,
    [266, 89, 1162, 597],
    'Current shift is a shortcut. Check the selected date and shift name before exporting.',
  ),
  table(
    ['Folder', 'Local time', 'Where to look'],
    [
      ['Morning Shift', '09:00 – 14:00', 'Same date'],
      ['Evening Shift', '14:00 – 21:00', 'Same date'],
      ['Night Shift', '21:00 – 06:00', 'Date the night shift started'],
      ['Off-Shift', '06:00 – 09:00', 'Same date'],
    ],
    [29, 28, 43],
  ),
  part(
    'Example from the night shift',
    'For a crate inspected at <b>02:15 on 30 December</b>, open <b>29 December</b> and choose <b>Night Shift</b>. After 06:00, check Off-Shift on 30 December.',
  ),
  note(
    'If Current shift shows an older date',
    'There may be no records for this period yet. The shortcut can open another available folder. Check the heading above the table.',
  ),
)

add(
  13,
  'Find a photo',
  'Trace a single crate',
  'Start with the crate ID in the alert. If you have only the time, open the correct shift and look down the Time column.',
  pic(
    5,
    [268, 102, 1156, 296],
    'The third row matches the alert on page 9. Select its small photo to open it.',
  ),
  steps(
    [
      'Choose a list',
      'Open a shift folder, or choose <b>Recent crate inspections</b> for the newest records. The <b>Previous</b> and <b>Next</b> buttons move between pages.',
    ],
    [
      'Narrow the results',
      'Type part of a crate ID or milk name. Under <b>Verdict</b>, choose <b>All</b>, <b>Passed</b>, <b>Warnings</b> or <b>Defects</b>. Clear the search and choose All to start over.',
    ],
  ),
  pair(
    pic(6, [330, 135, 780, 690], 'The first row opens this 24-pouch pass.'),
    stack(
      part(
        'Read the evidence',
        'Select the thumbnail. Check the ID, time, count, volume and note. Select <b>×</b> or press <b>Esc</b> to close.',
      ),
      part(
        'If the photo is missing',
        'Keep the ID and time. A record can remain after its photo expires. Ask support if recent photos are missing.',
      ),
    ),
    'middle',
  ),
)

add(
  14,
  'Export a spreadsheet',
  'Download a shift report',
  'Choose the period first. The same Export shift CSV button can download two different reports.',
  pic(
    5,
    [268, 0, 1152, 165],
    'This heading is Recent crate inspections. A selected folder shows its shift and date here.',
  ),
  table(
    ['Report you need', 'What to select before export'],
    [
      [
        'A named time window',
        'Choose a day and a shift folder. Check the date and shift above the table. This downloads the full folder file.',
      ],
      [
        'Since the last reset',
        'Use <b>Back</b> to leave any selected shift. Open the table if needed. Check it says <b>Recent crate inspections</b>. This downloads all saved inspections for the active counters.',
      ],
    ],
    [33, 67],
  ),
  steps(
    [
      'Select Export shift CSV',
      'Wait for the download. Look in the browser’s Downloads list for a file beginning <b>aavin_audit_</b>.',
    ],
    [
      'Open and check the file',
      'Use Excel or LibreOffice Calc. Confirm the period, the first and last records, and a known crate ID. Store the file in the approved shift folder.',
    ],
    [
      'If a record appears to be missing',
      'Search the downloaded file. The recent list is short. A selected folder shows up to 500 records. Search and Verdict filters only change the screen.',
    ],
  ),
  note(
    'Check for warnings first',
    'If the screen says the folder totals may be partial, tell support before relying on the file. A failed download is a reason to check the report before resetting.',
    'warn',
  ),
)

add(
  15,
  'Reset the counters',
  'Close one shift and start the next',
  'Only use Reset shift counters at an agreed handover. It starts a fresh set of totals for everyone on this line.',
  steps(
    [
      'Finish the last inspection',
      'Wait for a clear inspection area and check the last crate in the Audit Log. Tell the next operator about any unresolved issues.',
    ],
    [
      'Save the outgoing report',
      'Download the report for the active counters and open it to check the last crate. Record the totals and reset time. ' +
        see(14, 'Export a spreadsheet'),
    ],
    [
      'Open Live Operations',
      'Below the result, select <b>Reset shift counters</b>. If the period or report is wrong, choose <b>Cancel</b>.',
    ],
  ),
  pic('reset', [496, 363, 448, 235], 'The red Reset shift button confirms the change.', 73),
  part(
    'Confirm once and check the result',
    'Choose <b>Reset shift</b>. Look for <b>Shift counters reset.</b> Check that the count starts again at zero and that <b>Shift started</b> has changed in Shift Analytics. Previous records stay in the archive.',
  ),
  note(
    'If the reset is deferred',
    'Wait for the last records to save. Check the start time before trying again. If a warning remains, call support and leave the counters alone.',
    'warn',
  ),
)

group = 'Manage the camera'
add(
  16,
  'Inspection settings',
  'Check the inspection settings',
  'Open Settings & Diagnostics. Changes affect every screen on this line. Record the old values before making an approved change.',
  pair(
    pic('settings', [850, 88, 571, 379], 'Inspection settings. The example shows 40% and both boxes selected.'),
    part(
      'Confidence threshold',
      'The slider goes from 10% to 90%. A higher setting may miss faint pouches. A lower setting may count more doubtful shapes. Leave the approved value in place.',
    ),
    'middle',
  ),
  steps(
    [
      'Check automatic recording',
      'Select <b>Automatically log inspected crates</b> for normal automatic recording. Clearing it turns off automatic saving.',
    ],
    [
      'Check the counting rule',
      '<b>±1 Precision error correction</b> allows the one-pouch adjustment. Strict Pure Vision can override this choice. ' +
        see(7, 'Counting modes'),
    ],
    [
      'Save and verify',
      'Select <b>Save inspection settings</b>. Check for <b>Settings saved.</b> Return to Live Operations and confirm the mode and <b>Auto-log ON</b>.',
    ],
  ),
  note(
    'After the system restarts',
    'Check these settings again. The threshold starts at 40% and automatic logging starts on. The system remembers the saved counting rule.',
  ),
)

add(
  17,
  'Switch camera or try a clip',
  'Change the video input',
  'Only switch sources during an approved break in inspection. While a test runs, the dashboard cannot watch the production line.',
  pair(
    pic('choice', [269, 87, 575, 382], 'Example camera list. Choose your line’s live camera.'),
    stack(
      part(
        'Select a camera',
        'Open <b>Settings & Diagnostics</b>. Choose <b>Refresh sources</b> if the list is out of date.',
      ),
      part(
        'Apply the change',
        'Open <b>Video input</b>, choose the approved line camera, then select <b>Apply camera source</b>.',
      ),
    ),
    'middle',
  ),
  note(
    'Choosing a file starts the test',
    'Under <b>Upload a conveyor test video</b>, choosing a valid clip uploads and activates it immediately. Use an approved MP4 or MKV comfortably below 512 MB.',
    'warn',
  ),
  pic(
    'simulation',
    [279, 526, 669, 61],
    'Simulation (read-only) means test crates are excluded from the production records.',
    90,
  ),
  part(
    'Return to the line',
    'Select the original live camera and choose <b>Apply camera source</b>. Refresh diagnostics. Check <b>Active source</b> and <b>LIVE</b>. Confirm the picture matches the line, the test label is gone and automatic logging is on.',
  ),
  note(
    'Before normal work resumes',
    'Confirm that the next known crate appears once in the Audit Log. If you still see Replay, Simulation or a wrong picture, tell the shift lead.',
    'ok',
  ),
)

add(
  18,
  'Read diagnostics',
  'Give support the right details',
  'Use Settings & Diagnostics to collect information about the fault. You can do this without changing any settings.',
  pic('settings', [272, 480, 1152, 308], 'Simulation example. Select Refresh diagnostics for a new reading.'),
  table(
    ['Read this field', 'Tell support'],
    [
      ['Active source', 'The camera type. Leave out the address.'],
      ['Pipeline', 'Read the exact word, such as LIVE, STALE, ERROR, REPLAY or SIM.'],
      ['Capture, Inference, Stream', 'Read out the speeds and say whether they change.'],
      ['Frame age', 'Say if this keeps rising or the picture is stuck.'],
      ['App version', 'Read the version from the lower row.'],
    ],
    [33, 67],
  ),
  part(
    'What to say',
    '“On line 2 at 14:12, the camera picture stopped changing. The last saved crate was at 14:11. The screen says Camera feed paused. We have flagged the affected crates.”',
  ),
  note(
    'Protect the sign-in details',
    'Read out the relevant fields. Keep operator tokens, full camera addresses and technical logs out of messages and shift reports.',
  ),
)

group = 'Handle problems'
add(
  19,
  'When logging stops',
  'When logging stops',
  'A picture can keep moving even when no new inspections are saved. Check the message first.',
  note(
    'Persistence degraded or logging paused',
    'Have the authorised person stop the conveyor under the plant procedure. Call the shift lead and engineering immediately. Keep track of crates since the last confirmed record. Do not reset the counters.',
    'danger',
  ),
  table(
    ['What you see', 'What to do'],
    [
      [
        'Connecting, Reconnecting or Data delayed',
        'Treat the figures as old. Check the operator screen and the kiosk. Report the last live time if the message remains.',
      ],
      [
        'Camera standby or Starting camera',
        'Wait for a current picture before relying on the count. Check the selected source with the shift lead.',
      ],
      [
        'Camera feed paused or Camera unavailable',
        'Report the time and last recorded ID. Ask the shift lead to follow the plant procedure for unverified crates.',
      ],
      [
        'Vision pipeline error',
        'The system cannot reliably inspect the line. Call engineering. Record the status and the last good inspection.',
      ],
      [
        'Live picture, no records',
        'Check the selected camera, test labels and Auto-log. Check Recent crate inspections with filters cleared. Escalate any gap.',
      ],
    ],
    [36, 64],
  ),
  part(
    'Before returning to normal work',
    'Get clearance from the shift lead. Check a fresh picture, correct counting mode, <b>Auto-log ON</b> and one saved row for a known crate. Keep the gap on the handover sheet until it is checked.',
  ),
  part(
    'Useful pages',
    see(13, 'Look up a crate') +
      ' &nbsp; &nbsp; ' +
      see(18, 'Read diagnostics') +
      ' &nbsp; &nbsp; ' +
      see(20, 'Handover sheet'),
  ),
)

add(
  20,
  'Handover sheet',
  'Shift handover sheet',
  'Print a copy for each handover. Keep the sheet with the report for this line. Leave tokens and passwords off the form.',
  lines(
    'Date and shift',
    'Line and camera',
    'Outgoing operator',
    'Incoming operator',
    'Shift lead and extension',
    'Engineering contact and extension',
  ),
  part(
    'Last confirmed inspection',
    'Use the saved row in the Audit Log. Include the date for a shift that crosses midnight.',
  ),
  lines(
    'Crate ID',
    'Time and product',
    'Inspected / passed / defects',
    'Pouches / litres',
    'Report name and location',
    'Reset time, if authorised',
  ),
  checks(
    'Checked the report period and final crate.',
    'Explained any held crates, missing records or changes to settings.',
    'Checked the incoming camera view and recording mode.',
    'Locked the outgoing session and confirmed the change.',
  ),
  lines(
    'Outstanding issue and affected times',
    'Person following up',
    'Outgoing initials',
    'Incoming initials',
  ),
)
