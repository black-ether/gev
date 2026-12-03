const { program } = require('commander');

program
  .option('-d, --debug', 'enable debug output')
  .option('--port <n>', 'port to listen on', '8080')
  .option('--host <h>', 'host to bind to', 'localhost');

program.parse();
