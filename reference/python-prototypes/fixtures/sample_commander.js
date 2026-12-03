const { program } = require('commander');

program
  .command('serve')
  .description('Start the server')
  .action(() => {});

program
  .command('build <target>')
  .description('Build the target')
  .action(() => {});

program.parse();
